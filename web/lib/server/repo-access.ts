import "server-only";
import type { RepoRecord } from "@/lib/store";
import { store } from "./store";

/** Repository `owner/name` of the active organization, or `null` (same response if absent or in another org). */
export async function findOrgRepo(orgId: string, fullName: string): Promise<RepoRecord | null> {
  const ws = await store.getWorkspaceByOrg(orgId);
  if (!ws) return null;
  const repos = await store.listWorkspaceRepos(ws.id);
  return repos.find((r) => r.githubRepo === fullName) ?? null;
}

export async function findOrgRepoById(orgId: string, id: string): Promise<RepoRecord | null> {
  if (!/^[0-9a-f-]{36}$/i.test(id)) return null;
  const ws = await store.getWorkspaceByOrg(orgId);
  const repo = await store.getRepo(id);
  return ws && repo && repo.workspaceId === ws.id ? repo : null;
}

/** Same, when it is enabled and its storage is ready. A database error propagates: it is not a missing repository. */
export async function findReadyRepo(orgId: string, id: string): Promise<RepoRecord | null> {
  const repo = await findOrgRepoById(orgId, id);
  return repo?.enabled && (repo.storageProvider !== "managed_github" || repo.provisioningState === "ready") ? repo : null;
}

export async function findOrgManagedRepo(orgId: string, repoSlug: string): Promise<RepoRecord | null> {
  const ws = await store.getWorkspaceByOrg(orgId);
  if (!ws) return null;
  const slug = repoSlug.toLowerCase();
  const repos = await store.listWorkspaceRepos(ws.id);
  return repos.find((r) => r.storageProvider === "managed_github" && (r.repoSlug ?? "").toLowerCase() === slug) ?? null;
}
