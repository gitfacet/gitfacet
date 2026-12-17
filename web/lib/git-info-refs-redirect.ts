import { isReservedWorkspaceSlug, RESERVED_WORKSPACE_SECTIONS } from "./workspace-paths.ts";

const NO_STORE = "no-store";
const WORKSPACE_RE = /^[a-z0-9][a-z0-9-]{1,38}$/;
const OWNER_RE = /^[a-z0-9][a-z0-9_-]{0,38}$/;
const NAME_RE = /^[a-z0-9._-]+$/;

export type GitInfoRefsParams = {
  workspace?: string;
  owner?: string;
  repo?: string;
};

/** Exact public path shape handled by the redirect route. */
export function isGitInfoRefsPath(pathname: string): boolean {
  const parts = pathname.split("/");
  const workspace = parts[1] ?? "";
  if (!WORKSPACE_RE.test(workspace) || isReservedWorkspaceSlug(workspace)) return false;
  if (parts.length === 7) return parts[2] === "gh" && parts[3] !== "" && parts[4] !== "" && parts[5] === "info" && parts[6] === "refs";
  if (parts.length !== 5 || parts[3] !== "info" || parts[4] !== "refs") return false;
  const repo = (parts[2] ?? "").replace(/\.git$/i, "").toLowerCase();
  return (
    !!repo &&
    NAME_RE.test(repo) &&
    repo !== "." &&
    repo !== ".." &&
    !repo.endsWith(".git") &&
    !repo.startsWith("-") &&
    repo.length <= 100 &&
    !RESERVED_WORKSPACE_SECTIONS.has(repo)
  );
}

function noStore(status: number, headers?: HeadersInit): Response {
  const out = new Headers(headers);
  out.set("Cache-Control", NO_STORE);
  return new Response(null, { status, headers: out });
}

/**
 * The public URL is deployment configuration, never request data. Require an origin-shaped URL
 * so a malformed value cannot turn a repository path into a relative or credential-bearing URL.
 */
function publicGatewayOrigin(): string | null {
  const raw = (process.env.GITACL_PUBLIC_URL || "https://git.gitfacet.com").trim().replace(/\/+$/, "");
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return null;
  }
  const isLoopback = url.hostname === "localhost" || url.hostname === "127.0.0.1" || url.hostname === "[::1]";
  const validScheme = url.protocol === "https:" || (url.protocol === "http:" && isLoopback);
  if (!validScheme || url.username || url.password || url.search || url.hash) {
    return null;
  }
  if (url.pathname !== "" && url.pathname !== "/") return null;
  return url.origin;
}

function normalizedRepository(params: GitInfoRefsParams): string | null {
  const { workspace, owner, repo } = params;
  if (!workspace || !owner || !repo || !WORKSPACE_RE.test(workspace) || isReservedWorkspaceSlug(workspace)) return null;

  const ownerLower = owner.toLowerCase();
  const name = repo.endsWith(".git") ? repo.slice(0, -4) : repo;
  const nameLower = name.toLowerCase();
  if (!OWNER_RE.test(ownerLower) || !NAME_RE.test(nameLower) || nameLower.endsWith(".git")) return null;

  // Match the gateway's RepoPath validation before constructing the redirect. This rejects dots,
  // empty segments, path separators and encoded/path-control characters that cannot be a segment.
  const repoPath = `${workspace}/gh/${ownerLower}/${nameLower}`;
  if (repoPath.length > 255 || repoPath.split("/").some((segment) => segment.length > 100 || segment === "." || segment === ".." || segment.startsWith("-") || segment.endsWith(".git") || !/^[A-Za-z0-9._-]+$/.test(segment))) {
    return null;
  }
  return repoPath;
}

function normalizedManagedRepository(params: Pick<GitInfoRefsParams, "workspace" | "repo">): string | null {
  const workspace = params.workspace ?? "";
  const raw = params.repo ?? "";
  const name = /\.git$/i.test(raw) ? raw.slice(0, -4) : raw;
  const lower = name.toLowerCase();
  if (!WORKSPACE_RE.test(workspace) || isReservedWorkspaceSlug(workspace) || !name || !NAME_RE.test(lower)) return null;
  if (lower === "." || lower === ".." || lower.startsWith("-") || lower.endsWith(".git") || lower.length > 100 || RESERVED_WORKSPACE_SECTIONS.has(lower)) return null;
  return `${workspace}/${lower}`;
}

/** Build the canonical gateway URL for a web `info/refs` request. */
export function gitInfoRefsRedirect(request: Request, params: GitInfoRefsParams): Response {
  const repository = normalizedRepository(params);
  const origin = publicGatewayOrigin();
  if (!repository) return noStore(404);
  if (!origin) return noStore(503);

  const source = new URL(request.url);
  const target = new URL(`${origin}/${repository}.git/info/refs`);
  target.search = source.search;
  return noStore(308, { Location: target.href });
}

export function managedGitInfoRefsRedirect(
  request: Request,
  params: { workspace?: string; repo?: string },
): Response {
  const repository = normalizedManagedRepository(params);
  const origin = publicGatewayOrigin();
  if (!repository) return noStore(404);
  if (!origin) return noStore(503);
  const source = new URL(request.url);
  const target = new URL(`${origin}/${repository}.git/info/refs`);
  target.search = source.search;
  return noStore(308, { Location: target.href });
}

export function methodNotAllowed(): Response {
  return noStore(405, { Allow: "GET" });
}
