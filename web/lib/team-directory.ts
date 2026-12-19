import { allSeesSomething, resolve } from "./acl.ts";
import type { ReaderCoreContext } from "./reader.ts";
import { IDENTITIES_PATH, USERS_PATH, parseIdentities, type Identity } from "./identities.ts";
import type { ServiceAccount } from "../components/team/service-accounts-panel";

export type TeamDirectory =
  | { kind: "ok"; identities: Identity[]; services: ServiceAccount[]; me: string | null; superAdmin: boolean; legacy: boolean; newcomerSees?: boolean }
  | { kind: "unlisted" }
  | { kind: "hidden" }
  | { kind: "error" };

type Context = Extract<ReaderCoreContext<unknown>, { kind: "ok" }>;

export async function resolveTeamDirectory(
  ctx: ReaderCoreContext<unknown>,
  readBlob: (source: unknown, path: string) => Promise<{ content_base64: string }>,
  ownsServiceAccount: (key: { machineId: string; workspaceId: string; repoId: string }) => Promise<boolean>,
): Promise<TeamDirectory> {
  if (ctx.kind === "error") return { kind: "error" };
  if (ctx.kind === "empty") return { kind: "unlisted" };
  if (ctx.kind === "none" || ctx.kind === "disabled") return { kind: "hidden" };
  const reader = ctx as Context;
  const { model, me } = reader;
  if (!me) return { kind: "unlisted" };
  const superAdmin = model.org.admins.includes(me);
  const rootRole = reader.facetRoles ? (reader.facetRoles[""] ?? "none") : resolve(model, me, "", "dir").role;
  if (!superAdmin && rootRole === "none") return { kind: "hidden" };
  try {
    const directoryPath = model.org.directoryPath === USERS_PATH ? USERS_PATH : IDENTITIES_PATH;
    const directoryBlob = await readBlob(reader.source, directoryPath);
    const parsed = parseIdentities(Buffer.from(directoryBlob.content_base64, "base64").toString("utf8"));
    const identities = parsed.map((identity) => ({ ...identity, admin: model.org.admins.includes(identity.name) }));
    const services = await Promise.all(
      identities.filter((identity) => identity.type === "service").map(async (identity) => ({
        name: identity.name,
        owner: identity.owner,
        machineId: identity.sub,
        registered: identity.sub
          ? await ownsServiceAccount({ machineId: identity.sub, workspaceId: reader.record.workspaceId, repoId: reader.record.id })
          : false,
      })),
    );
    return {
      kind: "ok",
      identities,
      services,
      me,
      superAdmin,
      legacy: model.org.directoryPath === USERS_PATH,
      ...(superAdmin ? { newcomerSees: allSeesSomething(model) } : {}),
    };
  } catch {
    return { kind: "error" };
  }
}
