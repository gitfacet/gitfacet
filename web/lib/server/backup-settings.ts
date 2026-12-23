import "server-only";
import { after } from "next/server";
import { mayExport, type BackupSettingsDeps, type DestinationChoice } from "@/lib/backup-settings";
import { configureOwnBackup, listBackups, removeBackup, retryBackup } from "@/lib/backup-store";
import { GitHubHttpError } from "@/lib/github-app";
import { inspectDestination } from "@/lib/github-backup";
import { purgeGateway } from "@/lib/gateway-purge";
import type { WorkspaceRow } from "@/lib/store";
import { auditRequest } from "./audit-request";
import { pgPool } from "./db";
import { githubApiUrl } from "./env";
import { backUpNow } from "./github-backup";
import { githubClient, tokens } from "./github-token";
import { findOrgRepoById } from "./repo-access";
import type { Session } from "./session";
import { store } from "./store";
import { webhookAccess } from "./webhook-events";

/** Whether this person can read everything the backup would copy. */
export async function canExport(workspace: Pick<WorkspaceRow, "id" | "orgId">, repoId: string, userId: string): Promise<boolean> {
  const access = webhookAccess(workspace);
  const acl = await access.acl(repoId);
  return !!acl && mayExport(acl, await access.personName(userId, acl));
}

export async function backupStatus(workspaceId: string, repoId: string) {
  return (await listBackups(pgPool, workspaceId)).find((b) => b.repoId === repoId) ?? null;
}

/** Private, apparently empty repositories of the connected GitHub accounts. PUT checks the chosen one again. */
export async function destinationChoices(workspaceId: string): Promise<{ choices: DestinationChoice[]; accounts: string[]; incomplete: boolean }> {
  const installations = (await store.listInstallations(workspaceId)).filter((i) => i.status === "active");
  let incomplete = false;
  const lists = await Promise.all(installations.map(async (i) => {
    try {
      const repos = await githubClient().listInstallationRepos(await tokens().metadataToken(i.installationId));
      return repos.filter((r) => r.private && !r.archived && !r.size)
        .map((r) => ({ installationId: i.installationId, repoId: r.id, name: r.full_name.toLowerCase() }));
    } catch {
      incomplete = true;
      return [];
    }
  }));
  return { choices: lists.flat().sort((a, b) => a.name.localeCompare(b.name)), accounts: installations.map((i) => i.accountLogin), incomplete };
}

export function backupSettingsDeps(req: Request, session: Session | null): BackupSettingsDeps {
  return {
    session,
    appUrl: process.env.APP_URL,
    async repo(orgId, repoId) {
      const repo = await findOrgRepoById(orgId, repoId);
      return repo?.storageProvider === "managed_github" ? { id: repo.id, workspaceId: repo.workspaceId } : null;
    },
    status: backupStatus,
    async mayExport(repoId, userId) {
      const workspace = session?.orgId ? await store.getWorkspaceByOrg(session.orgId) : null;
      return !!workspace && canExport(workspace, repoId, userId);
    },
    async installation(workspaceId, installationId) {
      const i = await store.getInstallation(installationId);
      return i && i.workspaceId === workspaceId && i.status === "active" ? { accountId: i.accountId } : null;
    },
    async inspect(installationId, accountId, targetId) {
      let token: string;
      try {
        ({ token } = await githubClient().createInstallationToken(tokens().appJwt(), installationId, {
          repository_ids: [targetId], permissions: { contents: "read", metadata: "read" },
        }));
      } catch (error) {
        // GitHub answers 422 for a repository outside the installation.
        if (error instanceof GitHubHttpError && (error.status === 422 || error.status === 404)) return { error: "not_found" };
        throw error;
      }
      return inspectDestination(targetId, accountId, token, { apiUrl: githubApiUrl().replace(/\/+$/, ""), fetch });
    },
    configure: (input) => pgPool.withTransaction((tx) => configureOwnBackup(tx, input)),
    // Once the answer is sent: a long history takes longer than a request should.
    start: (repoId) => after(() => backUpNow(repoId)),
    remove: (workspaceId, repoId) => removeBackup(pgPool, workspaceId, repoId),
    retry: (workspaceId, repoId) => retryBackup(pgPool, workspaceId, repoId),
    forget: (workspaceId, target) => purgeGateway({ operation: "repository", tenant_id: workspaceId, repo: target }),
    audit: (action, repoId, metadata) => auditRequest(req, session, { action, resourceType: "repository", resourceId: repoId, metadata }),
  };
}
