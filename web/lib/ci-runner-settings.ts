import { z } from "zod";
import { createAppJwt, createGitHubClient, parsePrivateKey, type GitHubConfig } from "./github-app.ts";
import { CI_ORG, type CiRunnerConfig } from "./github-ci-config.ts";
import type { ciRunnerBindings } from "./server/ci-runner-bindings.ts";
import { checkOrigin, isAdmin, type OrgSession } from "./org.ts";

export const ciInstallationSchema = z.strictObject({
  org: z.string().regex(CI_ORG).toLowerCase(),
  installationId: z.number().int().positive().max(Number.MAX_SAFE_INTEGER),
});
export type CiInstallation = z.infer<typeof ciInstallationSchema>;

export async function verifyCiInstallation(target: CiInstallation, config: CiRunnerConfig, github: GitHubConfig, accountId: number) {
  if (config.mode !== "github" || !config.appId || !config.privateKey) return false;
  const { jwt } = createAppJwt(config.appId, parsePrivateKey(config.privateKey), Math.floor(Date.now() / 1000));
  const app = await createGitHubClient(github).getInstallation(jwt, target.installationId);
  return app?.id === target.installationId && app.suspended_at === null && app.account?.type === "Organization" &&
    app.account.id === accountId && app.account.login.toLowerCase() === target.org;
}

type SettingsDeps = ReturnType<typeof ciRunnerBindings> & {
  session: OrgSession | null;
  appUrl?: string;
  mock: boolean;
  verify: (value: CiInstallation, accountId: number) => Promise<boolean>;
  read: (orgId: string) => Promise<CiInstallation | null | undefined>;
};

export async function ciRunnerSettings(req: Request, deps: SettingsDeps) {
  const orgId = deps.session?.orgId;
  if (!orgId || !isAdmin(deps.session)) return { status: 403, body: { error: "not_admin" } };
  if ((req.method !== "GET" || req.headers.has("origin")) && !checkOrigin(req.headers.get("origin"), deps.appUrl)) {
    return { status: 403, body: { error: "bad_origin" } };
  }
  const missing = { status: 404, body: { error: "no_workspace" } };
  if (req.method === "GET") {
    const runner = await deps.read(orgId);
    return runner === undefined ? missing : { status: 200, body: { runner } };
  }
  const refused = { status: 422, body: { error: "invalid_installation" } };
  let runner: CiInstallation | null = null;
  let accountId: number | null = null;
  if (req.method === "PUT") {
    const json = req.headers.get("content-type")?.split(";")[0].trim().toLowerCase() === "application/json";
    const parsed = ciInstallationSchema.safeParse(json ? await req.json().catch(() => null) : null);
    if (!parsed.success) return { status: 400, body: { error: "invalid_request" } };
    runner = parsed.data;
    if (!deps.mock) {
      // Check local ownership before asking GitHub about any caller-supplied ID.
      accountId = await deps.ownedAccountId(orgId, runner.org);
      if (!accountId || !await deps.verify(runner, accountId)) return refused;
    }
  } else if (req.method !== "DELETE") return { status: 405, body: { error: "method_not_allowed" } };
  if (!await deps.save(orgId, runner, accountId)) return runner ? refused : missing;
  return { status: 200, body: { runner } };
}
