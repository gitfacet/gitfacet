// URLs and names of a workspace and its repositories.
//
//   /<workspace>                          workspace dashboard
//   /<workspace>/<repo>                   GitFacet repository (reserved; none exist yet)
//   /<workspace>/gh/<gh_owner>/<gh_repo>  replica of a GitHub repository, named <workspace>/gh/<gh_owner>/<gh_repo>
//
// A workspace slug shares the first path segment with the app's own routes, so those names (and
// the gateway's) can never be a workspace slug.

/** First path segments the app or the gateway already uses. */
export const RESERVED_WORKSPACE_SLUGS: ReadonlySet<string> = new Set([
  // app routes
  "home", "docs", "team", "onboarding", "connect", "repos", "sign-in", "sign-up", "sso-callback", "llms-txt",
  "brand", "settings", "new", "gh", "favicon-ico", "robots-txt", "sitemap-xml",
  // gateway and platform
  "api", "healthz", "ready", "well-known", "admin", "login", "static", "git", "www", "next",
]);

export function isReservedWorkspaceSlug(slug: string): boolean {
  return RESERVED_WORKSPACE_SLUGS.has(slug.toLowerCase());
}

/** Dashboard of a workspace. */
export function workspacePath(slug: string): string {
  return `/${encodeURIComponent(slug)}`;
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
