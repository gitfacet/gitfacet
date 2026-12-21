// Shared repository authorization for the metadata endpoint and the legacy I4 token endpoint.
// Called only by the SaaS gateway (gitacl-tenant-saas), never by a browser.
// Dependencies are injected so logic can be tested without the auth store, Postgres, or GitHub.
import { ForbiddenError } from "./errors.ts";
import type { StorageProvider } from "./store.ts";
import { isOpaqueRepoName } from "./github-storage.ts";

/** Exposed repository: `enabled`, from an `active` installation, in a workspace of one of the orgs. */
export type RepoRow = {
  workspaceId: string;
  workspaceSlug: string;
  githubRepo: string;
  githubRepoId: number;
  installationId: number;
  defaultBranch: string;
  storageProvider?: StorageProvider;
  upstreamRepo?: string;
};

export type RepoToken = { token: string; expiresAt: string };

export type RepoAccessDeps = {
  /** Organizations the user belongs to (called on every valid request). */
  listUserOrgIds(userId: string): Promise<string[]>;
  /**
   * Single SQL query, called on every valid request, even with an empty list.
   * `workspace` (slug) limits the lookup to that workspace; `null` searches all of them.
   */
  findRepoForOrgs(repo: string, orgIds: string[], workspace: string | null): Promise<RepoRow | null>;
  /** Single SQL query for a machine bound to one workspace repository. */
  findRepoForMachine(machineId: string, repo: string, workspace: string | null): Promise<RepoRow | null>;
};

export type RepoTokenDeps = RepoAccessDeps & {
  /** Repo-scoped installation token. Throws `ForbiddenError` (-> 403) or another error (-> 503). */
  getRepoToken(row: RepoRow, opts: { refresh: boolean }): Promise<RepoToken>;
};

export type RepoTokenOk = {
  workspace_id: string;
  workspace_slug: string;
  repo: string;
  branch: string;
  token: string;
  expires_at: string;
  upstream_repo?: string;
};

type Denial =
  | { status: 400; body: { error: "invalid_request"; detail: string } }
  | { status: 403; body: { error: "forbidden" } }
  | { status: 503; body: { error: "unavailable" } };

export type RepoTokenResult = { status: 200; body: RepoTokenOk } | Denial;

type RepoAccessOk = {
  workspace_id: string;
  workspace_slug: string;
  repo: string;
  upstream_repo: string;
  default_branch: string;
  storage_provider: StorageProvider;
  installation_id: number;
  github_repo_id: number;
};

type Input = { user_id?: unknown; workspace?: unknown; repo?: unknown; refresh?: unknown };
type Log = (msg: string, err?: unknown) => void;

const REPO_RE = /^[a-z0-9_.-]+\/[a-z0-9_.-]+$/;
const USER_RE = /^user_[A-Za-z0-9]+$/;
const MACHINE_RE = /^mch_[A-Za-z0-9]+$/;
/** Workspace slug as `slugify` writes it (the first segment of `<workspace>/gh/<owner>/<repo>.git`). */
const WORKSPACE_RE = /^[a-z0-9][a-z0-9-]{1,38}$/;
export const MAX_REPO_LENGTH = 140;

/**
 * Strict `owner/name` (SEC-24.3): lowercase, two segments, no `.`/`..` segment,
 * no segment starting with `.` or ending with `.git`, at most 140 characters.
 */
export function isValidRepo(s: string): boolean {
  if (s.length > MAX_REPO_LENGTH || !REPO_RE.test(s)) return false;
  return s.split("/").every((seg) => seg !== "." && seg !== ".." && !seg.startsWith(".") && !seg.endsWith(".git"));
}

/** Human input: "Owner/Name", "owner/name.git", "https://github.com/owner/name" -> "owner/name". */
export function normalizeRepo(input: string): string | null {
  let s = input.trim().toLowerCase();
  s = s.replace(/^https?:\/\/github\.com\//, "").replace(/\/+$/, "").replace(/\.git$/, "");
  return isValidRepo(s) ? s : null;
}

export function isValidUserId(s: unknown): s is string {
  return typeof s === "string" && s.length <= 64 && USER_RE.test(s);
}

export function isValidMachineId(s: unknown): s is string {
  return typeof s === "string" && s.length <= 255 && MACHINE_RE.test(s);
}

const FORBIDDEN = { status: 403, body: { error: "forbidden" } } as const;
const UNAVAILABLE = { status: 503, body: { error: "unavailable" } } as const;

async function authorizeRepo(
  input: Input,
  deps: RepoAccessDeps,
  log: Log,
): Promise<{ status: 200; row: RepoRow; repo: string; refresh: boolean } | Denial> {
  const { user_id: userId, workspace: rawWorkspace = null, repo: rawRepo, refresh = false } = input;
  if (!isValidUserId(userId) && !isValidMachineId(userId)) {
    return { status: 400, body: { error: "invalid_request", detail: "user_id must be a user or machine id" } };
  }
  const repo = typeof rawRepo === "string" ? rawRepo.toLowerCase() : "";
  if (!isValidRepo(repo)) {
    return { status: 400, body: { error: "invalid_request", detail: "repo must be 'owner/name'" } };
  }
  const workspace = typeof rawWorkspace === "string" ? rawWorkspace.toLowerCase() : rawWorkspace;
  if (workspace !== null && (typeof workspace !== "string" || !WORKSPACE_RE.test(workspace))) {
    return { status: 400, body: { error: "invalid_request", detail: "workspace must be a workspace slug" } };
  }
  if (typeof refresh !== "boolean") {
    return { status: 400, body: { error: "invalid_request", detail: "refresh must be a boolean" } };
  }

  let row: RepoRow | null;
  try {
    if (isValidMachineId(userId)) {
      row = await deps.findRepoForMachine(userId, repo, workspace);
    } else {
      const orgIds = await deps.listUserOrgIds(userId);
      row = await deps.findRepoForOrgs(repo, orgIds, workspace);
    }
  } catch {
    log("repository authorization unavailable");
    return UNAVAILABLE;
  }
  if (!row || row.githubRepo !== repo || (workspace !== null && row.workspaceSlug !== workspace)) return FORBIDDEN;
  if (![row.githubRepoId, row.installationId].every((id) => Number.isSafeInteger(id) && id > 0)) return FORBIDDEN;

  if (row.storageProvider === "managed_github" && (!row.upstreamRepo || !isValidRepo(row.upstreamRepo) || !isOpaqueRepoName(row.upstreamRepo.split("/")[1]))) return UNAVAILABLE;
  return { status: 200, row, repo, refresh };
}

/** Explicit projection keeps credentials and raw database rows out of the response. */
export async function resolveRepoAccess(
  input: Input,
  deps: RepoAccessDeps,
  log: Log = (msg) => console.error(msg),
): Promise<{ status: 200; body: RepoAccessOk } | Denial> {
  const grant = await authorizeRepo(input, deps, log);
  if (grant.status !== 200) return grant;
  const { row, repo } = grant;
  return {
    status: 200,
    body: {
      workspace_id: row.workspaceId,
      workspace_slug: row.workspaceSlug,
      repo,
      upstream_repo: row.storageProvider === "managed_github" ? row.upstreamRepo! : repo,
      default_branch: row.defaultBranch,
      storage_provider: row.storageProvider ?? "byo_github",
      installation_id: row.installationId,
      github_repo_id: row.githubRepoId,
    },
  };
}

export async function resolveRepoToken(
  input: Input,
  deps: RepoTokenDeps,
  log: Log = (m, e) => console.error(m, e instanceof Error ? e.message : ""),
): Promise<RepoTokenResult> {
  const grant = await authorizeRepo(input, deps, log);
  if (grant.status !== 200) return grant;
  const { row, repo, refresh } = grant;
  try {
    const t = await deps.getRepoToken(row, { refresh });
    return {
      status: 200,
      body: {
        workspace_id: row.workspaceId,
        workspace_slug: row.workspaceSlug,
        repo,
        branch: row.defaultBranch,
        token: t.token,
        expires_at: t.expiresAt,
        ...(row.storageProvider === "managed_github" ? { upstream_repo: row.upstreamRepo } : {}),
      },
    };
  } catch (err) {
    if (err instanceof ForbiddenError || (err as Error)?.name === "ForbiddenError") return FORBIDDEN;
    log("repo-token: github unavailable", err);
    return UNAVAILABLE;
  }
}
