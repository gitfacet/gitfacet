import "server-only";
import type { RepoRecord } from "@/lib/store";
import { store } from "./store";

/** Dépôt `owner/name` de l'organisation Clerk active, ou `null` (même réponse si absent ou d'une autre organisation). */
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
