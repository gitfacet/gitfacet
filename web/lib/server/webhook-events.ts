import "server-only";
import { directoryName } from "@/lib/acl";
import type { CiRun } from "@/lib/ci-dispatch";
import type { CiConclusion } from "@/lib/ci-callback-service";
import { loadRepo } from "@/lib/github";
import type { RepoRecord, WorkspaceRow } from "@/lib/store";
import { webhookKey, type RepoChange } from "@/lib/webhooks";
import { repoPublicId } from "@/lib/workspace-paths";
import { issuerUrl } from "./auth";
import { pgPool, query } from "./db";
import { githubApiUrl } from "./env";
import { readTokenForRepo } from "./github-token";
import { isOrgAdmin } from "./session";
import { store } from "./store";
import { emitCiRun, emitRepoChange, type AccessDeps } from "./webhooks";

const usable = (repo: RepoRecord | null, workspaceId: string): repo is RepoRecord =>
  !!repo && repo.workspaceId === workspaceId && repo.enabled && !(repo.storageProvider === "managed_github" && repo.provisioningState !== "ready");

/** Reads the rules and the admin's directory name from their live sources, never from a cache. */
export function webhookAccess(workspace: Pick<WorkspaceRow, "id" | "orgId">): AccessDeps {
  return {
    async acl(repoId) {
      const repo = await store.getRepo(repoId);
      if (!usable(repo, workspace.id)) return null;
      const [owner, name] = repo.githubRepo.split("/");
      return loadRepo({ apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token: await readTokenForRepo(repo) });
    },
    async personName(userId, { model }) {
      if (!(await isOrgAdmin(userId, workspace.orgId))) return null;
      const { rows: [user] } = await query<{ email: string; emailVerified: boolean }>(`SELECT email, "emailVerified" FROM "user" WHERE id=$1`, [userId]);
      return user ? directoryName(model.org, userId, user.emailVerified ? [user.email] : [], issuerUrl()) : null;
    },
  };
}

export const webhookDeps = (workspace: Pick<WorkspaceRow, "id" | "orgId">) => ({
  db: pgPool,
  key: () => webhookKey({ WEBHOOK_SECRET_KEY: process.env.WEBHOOK_SECRET_KEY, BETTER_AUTH_SECRET: process.env.BETTER_AUTH_SECRET }),
  access: webhookAccess(workspace),
});

async function workspaceOf(workspaceId: string): Promise<WorkspaceRow | null> {
  const { rows: [row] } = await query<{ org_id: string }>("SELECT org_id FROM workspaces WHERE id=$1", [workspaceId]);
  return row ? store.getWorkspaceByOrg(row.org_id) : null;
}

/** Webhooks never fail or delay what triggered them. Only a fixed line is logged: no path, no branch. */
async function bestEffort(run: () => Promise<void>): Promise<void> {
  try {
    await run();
  } catch {
    console.error("webhooks: event not sent");
  }
}

type DispatchRequest = { trigger_event: RepoChange["trigger"]; ref: string; head_sha: string; changed_paths: string[]; pr_number?: number; explicitApproval: boolean };

/** Announces a push or pull request reported to the internal CI dispatch route. */
export function announceDispatch(envelope: { workspace: string; repo: string; request: DispatchRequest }): Promise<void> {
  return bestEffort(async () => {
    const workspace = await workspaceOf(envelope.workspace);
    if (!workspace) return;
    const upstream = envelope.repo.toLowerCase();
    const repo = (await store.listWorkspaceRepos(workspace.id)).find((r) =>
      r.githubRepo.toLowerCase() === upstream || `${r.storageOrg ?? ""}/${r.storageRepoName ?? ""}`.toLowerCase() === upstream) ?? null;
    if (!usable(repo, workspace.id)) return;
    const { request } = envelope;
    await emitRepoChange(webhookDeps(workspace), workspace.id, { id: repo.id, name: repoPublicId(workspace.slug, repo) }, {
      trigger: request.trigger_event,
      branch: request.ref,
      paths: request.changed_paths,
      headSha: request.head_sha,
      prNumber: request.pr_number,
      approval: request.explicitApproval,
    });
  });
}

/** Announces a finished CI job, to the same readers as its page (canReadCiRun). */
export function announceCiRun(run: CiRun, conclusion: CiConclusion): Promise<void> {
  return bestEffort(async () => {
    const workspace = await workspaceOf(run.workspace_id);
    const repo = await store.getRepo(run.repo_id);
    if (!workspace || !usable(repo, workspace.id)) return;
    await emitCiRun(webhookDeps(workspace), workspace.id, { id: repo.id, name: repoPublicId(workspace.slug, repo) }, {
      event: "ci_run",
      job_id: run.job_id,
      job_name: run.job_name,
      conclusion,
      branch: run.ref,
      folders: [...new Set([run.workflow_dir, ...(run.log_scope_folders ?? [])])],
    });
  });
}
