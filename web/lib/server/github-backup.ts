import "server-only";
import { claimBackup, finishBackup, stillAuthorized } from "@/lib/backup-store";
import { backUpMain } from "@/lib/github-backup";
import { pgPool } from "./db";
import { githubApiUrl, githubWebUrl } from "./env";
import { storageConfig, storageTokens } from "./github-storage";
import { githubClient, tokens } from "./github-token";

async function runOne() {
  const job = await claimBackup(pgPool);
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
  });
  await finishBackup(pgPool, job, result);
  if ("error" in result) console.warn(JSON.stringify({ event: "github_backup.failed", reason: result.error }));
  return true;
}

/** One job at a time per replica. A crashed worker's lease expires in Postgres. */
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
