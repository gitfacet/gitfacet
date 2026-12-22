import { resolve, type RepoModel } from "./acl.ts";
import { serializeCiRun, type CiRun } from "./ci-dispatch.ts";
export type CiRunsDeps = { loadMain(): Promise<RepoModel>; list(sha: string): Promise<CiRun[]>; get(jobId: string): Promise<CiRun | null>; logs(run: CiRun): Promise<Uint8Array> };
export class CiRunNotFound extends Error { constructor() { super("not_found"); this.name = "CiRunNotFound"; } }
export function canReadCiRun(model: RepoModel, caller: string, run: CiRun): boolean {
  // A filtered tree can omit a closed child and its .permissions. Resolving
  // that missing child against the nearest visible ancestor would leak logs.
  const scopes = new Set([run.workflow_dir, ...(run.log_scope_folders ?? [])]);
  return !!caller && [...scopes].every((folder) => {
    const visible = folder === "" || Object.hasOwn(model.perms, folder) ||
      model.entries.some(entry => entry.type === "dir" && entry.path === folder);
    return visible && resolve(model, caller, folder, "dir").role !== "none";
  });
}
export async function listCiRuns(deps: CiRunsDeps, caller: string, sha: string) { const model = await deps.loadMain(); return (await deps.list(sha)).filter((run) => canReadCiRun(model, caller, run)).map(serializeCiRun); }
export async function getCiRun(deps: CiRunsDeps, caller: string, jobId: string) { const model = await deps.loadMain(); const run = await deps.get(jobId); if (!run || !canReadCiRun(model, caller, run)) throw new CiRunNotFound(); return serializeCiRun(run); }
export async function getCiRunLogs(deps: CiRunsDeps, caller: string, jobId: string) { const model = await deps.loadMain(); const run = await deps.get(jobId); if (!run || !canReadCiRun(model, caller, run) || (run.runner_provider === "github_byo" ? !run.github_run_id : !run.runner_machine_id)) throw new CiRunNotFound(); return deps.logs(run); }
