// URLs and names of a workspace and its repositories.
//
//   /<workspace>                          workspace dashboard
//   /<workspace>/settings[/<section>]     workspace settings (so "settings" can never be a repo name)
//   /<workspace>/integrations[/<section>] AI assistant, Git, service accounts, tokens (any member)
//   /<workspace>/<repo>                   GitFacet repository (reserved; none exist yet)
//   /<workspace>/gh/<gh_owner>/<gh_repo>  replica of a GitHub repository, named <workspace>/gh/<gh_owner>/<gh_repo>
//
// A workspace slug shares the first path segment with the app's own routes, so those names (and
// the gateway's) can never be a workspace slug.

import type { RepoRecord } from "./store.ts";

/** First path segments the app or the gateway already uses. */
export const RESERVED_WORKSPACE_SLUGS: ReadonlySet<string> = new Set([
  // app routes
  "home", "docs", "guides", "team", "onboarding", "connect", "repos", "sign-in", "sign-up", "sso-callback", "llms-txt",
  "request-access", "enroll", "accept-invitation", "oauth", "device",
  "brand", "settings", "integrations", "new", "gh", "favicon-ico", "robots-txt", "sitemap-xml",
  // public website, including pages planned but not built yet
  "product", "security", "compare",
  "manifesto", "pricing", "customers", "about", "blog", "company", "legal", "privacy",
  "terms", "solutions", "changelog",
  // gateway and platform
  "api", "healthz", "ready", "well-known", "admin", "login", "static", "git", "www", "next",
]);

export function isReservedWorkspaceSlug(slug: string): boolean {
  return RESERVED_WORKSPACE_SLUGS.has(slug.toLowerCase());
}

export const SLUG_MIN = 2;
export const SLUG_MAX = 39;

/** Suggests a public organization handle from a workspace name. */
export function suggestOrgHandle(name: string): string {
  return name
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, SLUG_MAX)
    .replace(/^-+|-+$/g, "");
}

export type SlugProblem = "too_short" | "too_long" | "invalid_chars" | "bad_edges" | "reserved";

/**
 * Why `slug` can't be a workspace URL, or `null` if it can. Lowercase letters, digits and single
 * hyphens, 2 to 39 characters, starting and ending with a letter or digit. The gateway accepts
 * the same set (`is_workspace_slug`), so a valid slug is always clonable.
 */
export function slugProblem(slug: string): SlugProblem | null {
  if (slug.length < SLUG_MIN) return "too_short";
  if (slug.length > SLUG_MAX) return "too_long";
  if (!/^[a-z0-9-]+$/.test(slug)) return "invalid_chars";
  if (slug.startsWith("-") || slug.endsWith("-") || slug.includes("--")) return "bad_edges";
  if (isReservedWorkspaceSlug(slug)) return "reserved";
  return null;
}

export const MANAGED_REPO_SLUG_MAX = 100;
export type ManagedRepoSlugProblem = "empty" | "too_long" | "invalid_chars" | "bad_format" | "reserved";

/** Why a managed repository's public slug cannot be stored, or null when it can. */
export function managedRepoSlugProblem(slug: string): ManagedRepoSlugProblem | null {
  if (!slug) return "empty";
  if (slug.length > MANAGED_REPO_SLUG_MAX) return "too_long";
  if (slug !== slug.toLowerCase() || !/^[a-z0-9._-]+$/.test(slug)) return "invalid_chars";
  if (!/^[a-z0-9][a-z0-9._-]{0,99}$/.test(slug) || slug.includes("..") || slug.endsWith(".git")) return "bad_format";
  if (RESERVED_WORKSPACE_SECTIONS.has(slug)) return "reserved";
  return null;
}

export function isManagedRepoSlug(value: string): boolean {
  return managedRepoSlugProblem(value) === null;
}

/** Dashboard of a workspace. */
export function workspacePath(slug: string): string {
  return `/${encodeURIComponent(slug)}`;
}

export function managedRepoName(slug: string, repoSlug: string): string {
  return `${slug}/${repoSlug}`;
}

export function managedRepoPath(slug: string, repoSlug: string): string {
  return `${workspacePath(slug)}/${encodeURIComponent(repoSlug)}`;
}

/** Settings of a managed repository (its GitHub backup), for workspace admins. */
export function managedRepoSettingsPath(slug: string, repoSlug: string): string {
  return `${managedRepoPath(slug, repoSlug)}/settings`;
}

export function managedReaderPath(slug: string, repoSlug: string, path = ""): string {
  const tail = path ? `/${path.split("/").map(encodeURIComponent).join("/")}` : "";
  return `${managedRepoPath(slug, repoSlug)}/read${tail}`;
}

/**
 * Path segments the app uses directly under a workspace (`/<workspace>/<segment>`), so they can
 * never name a GitFacet repository there.
 */
export const RESERVED_WORKSPACE_SECTIONS: ReadonlySet<string> = new Set(["settings", "integrations", "gh", "mcp"]);

/** Integrations of a workspace: connecting an AI assistant (no `section`), Git, service accounts or tokens. */
export function workspaceIntegrationsPath(slug: string, section?: "git" | "service-accounts" | "tokens"): string {
  return `${workspacePath(slug)}/integrations${section ? `/${section}` : ""}`;
}

/** Settings of a workspace (`section` is a sub-page, e.g. "team"). */
export function workspaceSettingsPath(slug: string, section?: "repositories" | "team" | "webhooks" | "audit-log"): string {
  return `${workspacePath(slug)}/settings${section ? `/${section}` : ""}`;
}

/** Display name of the replica of GitHub repository `owner/name` in a workspace. */
export function replicaName(slug: string, githubRepo: string): string {
  return `${slug}/gh/${githubRepo}`;
}

/** Page of the replica of GitHub repository `owner/name` in a workspace. */
export function replicaPath(slug: string, githubRepo: string): string {
  const [owner = "", name = ""] = githubRepo.split("/");
  return `${workspacePath(slug)}/gh/${encodeURIComponent(owner)}/${encodeURIComponent(name)}`;
}

/** Read-only reader of a replica, at repository path `path` ("" for its root). */
export function readerPath(slug: string, githubRepo: string, path = ""): string {
  const tail = path ? `/${path.split("/").map(encodeURIComponent).join("/")}` : "";
  return `${replicaPath(slug, githubRepo)}/read${tail}`;
}

type RepoPathRecord = Pick<RepoRecord, "storageProvider" | "repoSlug" | "githubRepo">;

export function isManagedRepo(repo: RepoPathRecord): boolean {
  return repo.storageProvider === "managed_github";
}

export function repoPublicId(workspaceSlug: string, repo: RepoPathRecord): string {
  return isManagedRepo(repo) ? managedRepoName(workspaceSlug, repo.repoSlug ?? "workspace") : repo.githubRepo;
}

export function repoDisplayName(workspaceSlug: string, repo: RepoPathRecord): string {
  return isManagedRepo(repo) ? managedRepoName(workspaceSlug, repo.repoSlug ?? "workspace") : replicaName(workspaceSlug, repo.githubRepo);
}

export function repoShortName(repo: RepoPathRecord): string {
  return isManagedRepo(repo) ? repo.repoSlug ?? "workspace" : repo.githubRepo.split("/")[1] ?? repo.githubRepo;
}

export function repoWebPath(workspaceSlug: string, repo: RepoPathRecord): string {
  return isManagedRepo(repo) ? managedRepoPath(workspaceSlug, repo.repoSlug ?? "workspace") : replicaPath(workspaceSlug, repo.githubRepo);
}

export function repoReaderPath(workspaceSlug: string, repo: RepoPathRecord, path = ""): string {
  return isManagedRepo(repo) ? managedReaderPath(workspaceSlug, repo.repoSlug ?? "workspace", path) : readerPath(workspaceSlug, repo.githubRepo, path);
}

/** Query string to carry over a redirect, keeping only the given keys. */
export function keepQuery(params: Record<string, string | string[] | undefined>, keys: readonly string[]): string {
  const q = new URLSearchParams();
  for (const k of keys) {
    const v = params[k];
    if (typeof v === "string") q.set(k, v);
  }
  const s = q.toString();
  return s ? `?${s}` : "";
}
