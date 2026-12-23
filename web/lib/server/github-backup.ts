import "server-only";
import { claimBackup, finishBackup, recheckBackup, stillAuthorized } from "@/lib/backup-store";
import { mayExport } from "@/lib/backup-settings";
import { backUpMain } from "@/lib/github-backup";
import { pgPool } from "./db";
import { githubApiUrl, githubWebUrl } from "./env";
import { storageConfig, storageTokens } from "./github-storage";
import { githubClient, tokens } from "./github-token";
import { webhookAccess } from "./webhook-events";

/** Copies in this process take turns: each may fetch a whole history. On `globalThis`, as Next can load this module twice. */
const turns = globalThis as typeof globalThis & { gitfacetBackupTurn?: Promise<unknown> };

function runOne(repoId?: string, head?: string): Promise<boolean> {
  const run = (turns.gitfacetBackupTurn ?? Promise.resolve()).then(() => copyNext(repoId, head));
  turns.gitfacetBackupTurn = run.catch(() => undefined);
  return run;
}

async function copyNext(repoId?: string, head?: string): Promise<boolean> {
  const job = await claimBackup(pgPool, repoId);
  if (!job) return false;
  const { source, target } = job;
  const [org, storageRepoName] = source.fullName.split("/");
  const result = await backUpMain(job, {
    apiUrl: githubApiUrl().replace(/\/+$/, ""),
    webUrl: githubWebUrl().replace(/\/+$/, ""),
    fetch,
    async sourceToken() {
      if (!storageConfig().shards.some((shard) => shard.org === org && shard.installationId === source.installationId))
        throw new Error("Unknown storage shard");
      return (await storageTokens().repoReadToken({
        installationId: source.installationId, storageRepoName, storageRepoId: source.id,
      })).token;
    },
    async targetToken() {
      // Pin the token to the original numeric ID, even across renames and transfers.
      return (await githubClient().createInstallationToken(tokens().appJwt(), target.installationId, {
        repository_ids: [target.id], permissions: { contents: "write", metadata: "read" },
      })).token;
    },
    authorized: () => stillAuthorized(pgPool, job),
    async mayExport(sha) {
      if (!job.admin) return false;
      const access = webhookAccess({ id: job.admin.workspaceId, orgId: job.admin.orgId });
      const acl = await access.acl(job.id);
      // The rules must be those of the copied commit: main moved, so try again later.
      if (acl && acl.sha !== sha) throw new Error("main moved");
      return !!acl && mayExport(acl, await access.personName(job.admin.userId, acl));
    },
  });
  await finishBackup(pgPool, job, result);
  if (head && "sha" in result && result.sha !== head) await recheckBackup(pgPool, job.id);
  if ("error" in result) console.warn(JSON.stringify({ event: "github_backup.failed", reason: result.error }));
  return true;
}

/**
 * Copies main if it is due, and again if it changed meanwhile. Run it in `after`: it can take minutes. `head` is the
 * commit main just got. A copy already running elsewhere holds the lease; the worker picks up what is left.
 */
export async function backUpNow(repoId: string, head?: string): Promise<void> {
  try {
    while (await runOne(repoId, head)) head = undefined;
  } catch {
    console.warn('{"event":"github_backup.copy_unavailable"}');
  }
}

/** Retries, and copies a restart interrupted. One job at a time per replica. A crashed worker's lease expires in Postgres. */
export function startBackups() {
  async function tick() {
    let delay = 30_000;
    try {
      if (await runOne()) delay = 1_000;
    } catch {
      console.warn('{"event":"github_backup.worker_unavailable"}');
    }
    setTimeout(tick, delay).unref();
  }
  setTimeout(tick, 5_000).unref();
}
