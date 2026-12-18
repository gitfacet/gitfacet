import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isValidRepo } from "./repo-token.ts";
import { isOpaqueRepoName } from "./github-storage.ts";
import { runGit } from "./storage-migration.ts";
import type { BackupJob, BackupFailure } from "./backup-store.ts";

type Repository = BackupJob["source"] & { ownerId?: number };
type BackupDeps = {
  sourceToken(): Promise<string>;
  targetToken(): Promise<string>;
  authorized(): Promise<boolean>;
  apiUrl: string;
  webUrl: string;
  fetch: typeof fetch;
  git?: typeof runGit;
};

class InvalidDestination extends Error {}

async function privateHead(repo: Repository, token: string, deps: BackupDeps) {
  async function get(suffix: string) {
    const url = `${deps.apiUrl}/repositories/${repo.id}${suffix}`;
    const res = await deps.fetch(url, {
      headers: { Authorization: `Bearer ${token}`, Accept: "application/vnd.github+json" },
      redirect: "error", cache: "no-store", signal: AbortSignal.timeout(8_000),
    });
    if (!res.ok) throw new Error("GitHub read failed");
    return res.json();
  }
  const meta = await get("");
  if (meta.id !== repo.id || meta.full_name?.toLowerCase() !== repo.fullName ||
      meta.private !== true || meta.visibility !== "private" || meta.archived || meta.disabled ||
      meta.default_branch !== "main" || (repo.ownerId !== undefined && meta.owner?.id !== repo.ownerId)) {
    throw new InvalidDestination();
  }
  const head = await get("/git/ref/heads/main");
  if (head.ref !== "refs/heads/main" || head.object?.type !== "commit" || !/^[0-9a-f]{40}$/.test(head.object?.sha))
    throw new InvalidDestination();
  return String(head.object.sha);
}

/** Only managed main is ever fetched. No checkout, filters, hooks, external fetch or ref deletion. */
export async function backUpMain(job: BackupJob, deps: BackupDeps): Promise<{ sha: string } | { error: BackupFailure }> {
  const { source, target } = job;
  const git = deps.git ?? runGit;
  try {
    if (!isValidRepo(source.fullName) || !isValidRepo(target.fullName) ||
        !isOpaqueRepoName(source.fullName.split("/")[1]) || source.id === target.id ||
        source.installationId === target.installationId ||
        ![source.id, source.installationId, target.id, target.installationId, target.ownerId].every((id) => Number.isSafeInteger(id) && id > 0) ||
        new URL(deps.webUrl).protocol !== "https:" || new URL(deps.apiUrl).protocol !== "https:")
      return { error: "identity" };
    const read = await deps.sourceToken();
    const sha = await privateHead(source, read, deps);
    const write = await deps.targetToken();
    const previous = await privateHead(target, write, deps);
    if (sha === previous) return (await deps.authorized()) ? { sha } : { error: "identity" };

    const dir = await mkdtemp(join(tmpdir(), "gitfacet-backup-"));
    try {
      await git(["init", "--bare", "--quiet"], dir, "", 5_000);
      // A pinned commit and its full ancestry, including hidden paths and ACLs.
      await git(["fetch", "--no-tags", `${deps.webUrl}/${source.fullName}.git`, sha], dir, read, 90_000);
      try {
        await git(["merge-base", "--is-ancestor", previous, sha], dir, "", 10_000);
      } catch {
        return { error: "diverged" };
      }
      // Recheck identity, privacy and the DB authorization after the long fetch.
      if ((await privateHead(target, write, deps)) !== previous) return { error: "diverged" };
      if (!(await deps.authorized())) return { error: "identity" };
      // The ancestry proof above makes the update fast-forward only. The exact
      // lease also rejects a concurrent rewind, deletion or replacement.
      await git(["push", `--force-with-lease=refs/heads/main:${previous}`, `${deps.webUrl}/${target.fullName}.git`,
                 `${sha}:refs/heads/main`], dir, write, 90_000);
      if ((await privateHead(target, write, deps)) !== sha) return { error: "diverged" };
      return { sha };
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  } catch (error) {
    // No provider messages, URLs, credentials or Git output in the status or logs.
    return { error: error instanceof InvalidDestination ? "identity" : "unavailable" };
  }
}
