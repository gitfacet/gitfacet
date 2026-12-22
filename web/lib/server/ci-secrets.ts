import "server-only";
import { CiRunnerNotConfiguredError } from "@/lib/github-ci-config";
import { isMap, parseDocument } from "yaml";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { readableRepo, writableRepo, noStore, fail } from "@/lib/server/repo-write";
import { findOrgManagedRepo } from "@/lib/server/repo-access";
import { query } from "@/lib/server/db";
import { MAX_PERMISSIONS_BYTES } from "@/lib/permissions-edit";
import { resolveRunnerTarget, type RunnerTarget } from "@/lib/ci-provider";
import { parseCiWorkflow, workflowDir, type CiJob } from "@/lib/ci-workflow";
import { UUID } from "@/lib/ci-runner-pools";
import { listPools, secretTarget } from "@/lib/server/ci-runner-pools";

import type { RepoRecord } from "@/lib/store";
import type { RepoModel } from "@/lib/acl";
import { declaredSecrets, humanFolderAdmin, SECRET_NAME, SECRET_QUOTA, validSecretName } from "@/lib/ci-secret-policy";

const OPAQUE = { error: "not_found", message: "Not found" };
export { SECRET_NAME, SECRET_QUOTA, validSecretName };

export { declaredSecrets, humanFolderAdmin };

export async function runnerTarget(repo: RepoRecord, folder = ""): Promise<RunnerTarget> {
  const { rows } = await query<{ org: string | null; installation_id: number | null }>("SELECT ci_runner_org AS org, ci_runner_installation_id AS installation_id FROM workspaces WHERE id = $1", [repo.workspaceId]);
  return resolveRunnerTarget(repo.workspaceId, repo.id, folder, rows[0]);
}

export async function contextForSecret(req: Request, repoId: string, folder: unknown) {
  if (typeof folder !== "string" || folder.length > 1024 || folder.includes("//") || folder.split("/").some((part) => !part || part === "." || part === "..")) return null;
  const session = await currentSession();
  const caller = await currentIdentity();
  if (!session?.orgId || !caller) return null;
  // Optional: a deposit made before the workflow that reads the folder can name its pool.
  const pool = new URL(req.url).searchParams.get("pool");
  if (pool !== null && !UUID.test(pool)) return null;
  return contextForSecretAs(session.orgId, repoId, folder, caller, pool);
}

export async function contextForSecretAs(orgId: string, repoId: string, folder: unknown, caller: { sub: string; emails: string[]; iss?: string }, pool?: string | null) {
  if (typeof folder !== "string" || folder.length > 1024 || folder.includes("//") || folder.split("/").some((part) => !part || part === "." || part === "..")) return null;
  let target = await readableRepo(orgId, repoId).catch(() => null);
  if ((!target || target instanceof Response) && /^[a-z0-9][a-z0-9_.-]{0,99}$/i.test(repoId)) {
    const managed = await findOrgManagedRepo(orgId, repoId).catch(() => null);
    if (managed) target = await readableRepo(orgId, managed.id).catch(() => null);
  }
  if (!target || target instanceof Response) return null;
  const head = await target.deps.loadHead();
  if (!humanFolderAdmin(head.model, folder, caller)) return null;
  const managed = () => runnerTarget(target.repo, folder);
  const cfg = (await listPools({ query }, target.repo.workspaceId)).length || pool
    ? await secretTarget({ query }, target.repo.workspaceId, await jobsReading(folder, head, target.deps), managed, pool)
    : await managed();
  return { repo: target.repo, deps: target.deps, model: head.model, sha: head.sha, folder, caller, target: cfg };
}

/** The jobs of main that receive this folder's secrets. */
async function jobsReading(folder: string, head: { sha: string; model: RepoModel }, deps: { readText: (sha: string, path: string) => Promise<string> }): Promise<CiJob[]> {
  const jobs: CiJob[] = [];
  for (const entry of head.model.entries) {
    const dir = entry.type === "file" ? workflowDir(entry.path) : null;
    if (dir === null) continue;
    // Dispatch skips an invalid workflow too.
    try { jobs.push(...Object.values(parseCiWorkflow(entry.path, await deps.readText(head.sha, entry.path), dir).jobs)); } catch { continue; }
  }
  return jobs.filter((job) => job.secrets_from === folder);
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

export { OPAQUE, noStore, fail };

export function runnerErrorResponse(error: unknown): Response {
  if (error instanceof CiRunnerNotConfiguredError) return fail(409, "ci_runner_not_configured", error.message);
  throw error;
}
