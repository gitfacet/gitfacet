import "server-only";
import { isMap, parseDocument } from "yaml";
import { directoryName, resolve, type RepoModel } from "@/lib/acl";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { readableRepo, writableRepo, noStore, fail } from "@/lib/server/repo-write";
import { findOrgManagedRepo } from "@/lib/server/repo-access";
import { query } from "@/lib/server/db";
import { MAX_PERMISSIONS_BYTES } from "@/lib/permissions-edit";
import { deriveSecretRunnerRepo } from "@/lib/ci-runners";
import { ciRunnerClient, ciRunnerConfig, type CiRunnerTarget } from "@/lib/server/ci-runners";
import type { RepoRecord } from "@/lib/store";

export const SECRET_NAME = /^[A-Z][A-Z0-9_]{0,63}$/;
export const SECRET_QUOTA = 100;
const OPAQUE = { error: "not_found", message: "Not found" };

export function validSecretName(name: unknown): name is string {
  return typeof name === "string" && SECRET_NAME.test(name) && !name.startsWith("GITHUB_") && !name.startsWith("GITFACET_");
}

export function declaredSecrets(model: RepoModel, folder: string): string[] {
  return [...(model.perms[folder]?.folder.secrets_ci || [])];
}

export function humanFolderAdmin(model: RepoModel, folder: string, caller: { sub: string; emails: string[]; iss?: string }): boolean {
  if (!folder || folder === ".org" || folder.startsWith(".org/")) return false;
  const perm = model.perms[folder];
  if (!perm || perm.folder.inherit || perm.folder.grants.some((g) => g.principal === "@all")) return false;
  const me = directoryName(model.org, caller.sub, caller.emails, caller.iss);
  return !!me && (model.org.directory || []).some((entry) => entry.name === me && entry.type !== "service") && resolve(model, me, folder, "dir").role === "admin";
}

export async function runnerTarget(repo: RepoRecord, folder = ""): Promise<CiRunnerTarget> {
  const cfg = ciRunnerConfig();
  const { rows } = await query<{ org: string | null; installation_id: number | null }>("SELECT ci_runner_org AS org, ci_runner_installation_id AS installation_id FROM workspaces WHERE id = $1", [repo.workspaceId]);
  const org = rows[0]?.org || cfg.org;
  const installationId = rows[0]?.installation_id == null ? (cfg.installationId ?? (cfg.mode === "mock" ? 1 : undefined)) : Number(rows[0].installation_id);
  if (!installationId) throw new Error("CI runner installation is not configured");
  return { org, installationId, repoName: deriveSecretRunnerRepo(repo.workspaceId, repo.id, folder) };
}

export async function contextForSecret(req: Request, repoId: string, folder: unknown) {
  if (typeof folder !== "string" || folder.length > 1024 || folder.includes("//") || folder.split("/").some((part) => !part || part === "." || part === "..")) return null;
  const session = await currentSession();
  const caller = await currentIdentity();
  if (!session?.orgId || !caller) return null;
  return contextForSecretAs(session.orgId, repoId, folder, caller);
}

export async function contextForSecretAs(orgId: string, repoId: string, folder: unknown, caller: { sub: string; emails: string[]; iss?: string }) {
  if (typeof folder !== "string" || folder.length > 1024 || folder.includes("//") || folder.split("/").some((part) => !part || part === "." || part === "..")) return null;
  let target = await readableRepo(orgId, repoId).catch(() => null);
  if ((!target || target instanceof Response) && /^[a-z0-9][a-z0-9_.-]{0,99}$/i.test(repoId)) {
    const managed = await findOrgManagedRepo(orgId, repoId).catch(() => null);
    if (managed) target = await readableRepo(orgId, managed.id).catch(() => null);
  }
  if (!target || target instanceof Response) return null;
  const head = await target.deps.loadHead();
  if (!humanFolderAdmin(head.model, folder, caller)) return null;
  const runnerRepo = deriveSecretRunnerRepo(target.repo.workspaceId, target.repo.id, folder);
  const cfg = await runnerTarget(target.repo, folder);
  return { repo: target.repo, deps: target.deps, model: head.model, sha: head.sha, folder, caller, target: { ...cfg, repoName: runnerRepo } };
}

export async function visibleSecretFolders(repoId: string): Promise<string[] | null> {
  const session = await currentSession();
  const caller = await currentIdentity();
  if (!session?.orgId || !caller) return null;
  const target = await readableRepo(session.orgId, repoId).catch(() => null);
  if (!target || target instanceof Response) return null;
  const head = await target.deps.loadHead();
  return Object.keys(head.model.perms).filter((folder) => humanFolderAdmin(head.model, folder, caller)).sort();
}

export async function declarationCommit(repoId: string, ctx: Awaited<ReturnType<typeof contextForSecret>>, next: string[]): Promise<string> {
  if (!ctx) throw new Error("not found");
  return declarationCommitAs((await currentSession())!.orgId!, ctx, next);
}

export async function declarationCommitAs(orgId: string, ctx: Awaited<ReturnType<typeof contextForSecretAs>>, next: string[]): Promise<string> {
  if (!ctx) throw new Error("not found");
  const writable = await writableRepo(orgId, ctx.repo.id, ctx.caller);
  if (writable instanceof Response) throw new Error("gateway unavailable");
  const path = ctx.folder ? `${ctx.folder}/.permissions` : ".permissions";
  const current = await writable.deps.readText(ctx.sha, path);
  const doc = parseDocument(current);
  if (!isMap(doc.contents)) throw new Error("invalid permissions document");
  const currentSecrets = doc.get("secrets", true);
  if (currentSecrets !== undefined && !isMap(currentSecrets)) throw new Error("invalid secrets declaration");
  if (currentSecrets === undefined) doc.set("secrets", doc.createNode({}));
  doc.setIn(["secrets", "ci"], next);
  const text = doc.toString({ lineWidth: 0 });
  if (new TextEncoder().encode(text).length > MAX_PERMISSIONS_BYTES) throw new Error("permissions file exceeds 65536 bytes");
  const commit = await writable.deps.createCommit(ctx.sha, { files: [{ path, text }], message: "Update CI secret declarations" });
  await writable.deps.compareAndSwap(ctx.sha, commit.sha);
  return commit.sha;
}

export { OPAQUE, noStore, fail, ciRunnerClient };
