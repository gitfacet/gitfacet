import { APP_PERMISSIONS, type GitHubClient } from "./github-app.ts";
import { ciInstallationSchema, type CiInstallation } from "./ci-runner-settings.ts";
import type { CallbackParams, CookieOp, Outcome } from "./github-install.ts";
import { createInstallState, STATE_TTL_SEC, verifyInstallState } from "./github-state.ts";
import { isAdmin, type OrgSession } from "./org.ts";

export const CI_INSTALL_COOKIE = "gf_ci_install";
const cookie = (value: string): CookieOp => ({
  name: CI_INSTALL_COOKIE, path: "/api/github/ci", value, maxAge: value ? STATE_TTL_SEC : 0,
});

type InstallDeps = {
  stateSecret: string;
  webUrl: string;
  appSlug: string;
  nowSec(): number;
  github: Pick<GitHubClient, "exchangeCode" | "listUserInstallations" | "getOrgMembership" | "revokeUserToken">;
  verify(target: CiInstallation, accountId: number): Promise<boolean>;
  save(orgId: string, value: CiInstallation): Promise<boolean>;
};

export function startCiInstall(session: OrgSession | null, deps: InstallDeps): Outcome | null {
  if (!session?.orgId || !isAdmin(session)) return null;
  const { state, nonce } = createInstallState(session.userId, session.orgId, deps.stateSecret, deps.nowSec());
  return {
    redirect: `${deps.webUrl.replace(/\/+$/, "")}/apps/${encodeURIComponent(deps.appSlug)}/installations/new?state=${encodeURIComponent(state)}`,
    cookies: [cookie(nonce)],
  };
}

export const clearCiInstall = () => cookie("");

export async function finishCiInstall(
  params: CallbackParams, session: OrgSession | null, nonce: string | null, deps: InstallDeps,
): Promise<boolean> {
  if (!session?.orgId || !isAdmin(session)) return false;
  const state = verifyInstallState(params.state, {
    secret: deps.stateSecret, cookieNonce: nonce, sessionUserId: session.userId, nowSec: deps.nowSec(),
  });
  if (!state || state.o !== session.orgId || !params.code || params.setup_action === "request") return false;
  if (!params.installation_id || !/^[1-9]\d*$/.test(params.installation_id)) return false;
  const id = Number(params.installation_id);
  if (!Number.isSafeInteger(id)) return false;

  const token = await deps.github.exchangeCode(params.code);
  try {
    // The callback ID alone is untrusted. Only query the App after the user
    // has proved access to this installation and control of the organization.
    const mine = await deps.github.listUserInstallations(token);
    const inst = mine.find((item) => item.id === id);
    if (!inst || inst.suspended_at !== null || inst.account?.type !== "Organization") return false;
    const { login, id: accountId } = inst.account;
    if (!Number.isSafeInteger(accountId) || accountId <= 0) return false;
    const target = ciInstallationSchema.safeParse({ org: login, installationId: id });
    if (!target.success) return false;
    const membership = await deps.github.getOrgMembership(token, login);
    if (!membership || membership === APP_PERMISSIONS || membership.state !== "active" || membership.role !== "admin") return false;
    if (!await deps.verify(target.data, accountId)) return false;
    return await deps.save(state.o, target.data);
  } finally {
    await deps.github.revokeUserToken(token).catch(() => undefined);
  }
}
