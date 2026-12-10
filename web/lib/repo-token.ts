// Interface interne I4 : « utilisateur Clerk + dépôt GitHub → jeton d'installation limité au dépôt ».
// Appelée uniquement par la passerelle SaaS (gitacl-tenant-saas), jamais par un navigateur.
// Les dépendances sont injectées pour tester la logique sans Clerk, Postgres ni GitHub.
import { ForbiddenError } from "./errors.ts";

/** Dépôt exposé : `enabled`, d'une installation `active`, dans l'espace de travail d'une des organisations. */
export type RepoRow = {
  workspaceId: string;
  workspaceSlug: string;
  githubRepo: string;
  githubRepoId: number;
  installationId: number;
  defaultBranch: string;
};

export type RepoToken = { token: string; expiresAt: string };

export type RepoTokenDeps = {
  /** Organisations Clerk dont l'utilisateur est membre (appelé à chaque demande valide). */
  listUserOrgIds(userId: string): Promise<string[]>;
  /**
   * Une seule requête SQL, appelée à chaque demande valide, même avec une liste vide.
   * `workspace` (slug) limits the lookup to that workspace; `null` searches all of them.
   */
  findRepoForOrgs(repo: string, orgIds: string[], workspace: string | null): Promise<RepoRow | null>;
  /** Jeton d'installation limité au dépôt. Lève `ForbiddenError` (→ 403) ou une autre erreur (→ 503). */
  getRepoToken(row: RepoRow, opts: { refresh: boolean }): Promise<RepoToken>;
};

export type RepoTokenOk = {
  workspace_id: string;
  workspace_slug: string;
  repo: string;
  branch: string;
  token: string;
  expires_at: string;
};

export type RepoTokenResult =
  | { status: 200; body: RepoTokenOk }
  | { status: 400; body: { error: "invalid_request"; detail: string } }
  | { status: 403; body: { error: "forbidden" } }
  | { status: 503; body: { error: "unavailable" } };

const REPO_RE = /^[a-z0-9_.-]+\/[a-z0-9_.-]+$/;
const USER_RE = /^user_[A-Za-z0-9]+$/;
/** Workspace slug as `slugify` writes it (the first segment of `<workspace>/gh/<owner>/<repo>.git`). */
const WORKSPACE_RE = /^[a-z0-9][a-z0-9-]{1,38}$/;
export const MAX_REPO_LENGTH = 140;

/**
 * `owner/name` strict (SEC-24.3) : minuscules, deux segments, aucun segment `.`/`..`,
 * aucun segment commençant par `.` ou finissant par `.git`, 140 caractères au plus.
 */
export function isValidRepo(s: string): boolean {
  if (s.length > MAX_REPO_LENGTH || !REPO_RE.test(s)) return false;
  return s.split("/").every((seg) => seg !== "." && seg !== ".." && !seg.startsWith(".") && !seg.endsWith(".git"));
}

/** Saisie humaine : "Owner/Name", "owner/name.git", "https://github.com/owner/name" → "owner/name". */
export function normalizeRepo(input: string): string | null {
  let s = input.trim().toLowerCase();
  s = s.replace(/^https?:\/\/github\.com\//, "").replace(/\/+$/, "").replace(/\.git$/, "");
  return isValidRepo(s) ? s : null;
}

export function isValidUserId(s: unknown): s is string {
  return typeof s === "string" && s.length <= 64 && USER_RE.test(s);
}

const FORBIDDEN = { status: 403, body: { error: "forbidden" } } as const;
const UNAVAILABLE = { status: 503, body: { error: "unavailable" } } as const;

export async function resolveRepoToken(
  input: { user_id?: unknown; workspace?: unknown; repo?: unknown; refresh?: unknown },
  deps: RepoTokenDeps,
  log: (msg: string, err?: unknown) => void = (m, e) => console.error(m, e instanceof Error ? e.message : ""),
): Promise<RepoTokenResult> {
  const { user_id: userId, workspace: rawWorkspace = null, repo: rawRepo, refresh = false } = input;
  if (!isValidUserId(userId)) {
    return { status: 400, body: { error: "invalid_request", detail: "user_id must be a Clerk user id (user_...)" } };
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

  // Coût constant : Clerk puis Postgres sont toujours appelés une fois, quel que soit le cas.
  // Dépôt inconnu, désactivé, installation suspendue ou non-membre donnent la même réponse.
  let row: RepoRow | null;
  try {
    const orgIds = await deps.listUserOrgIds(userId);
    row = await deps.findRepoForOrgs(repo, orgIds, workspace);
  } catch (err) {
    log("repo-token: clerk/postgres indisponible", err);
    return UNAVAILABLE;
  }
  if (!row) return FORBIDDEN;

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
      },
    };
  } catch (err) {
    if (err instanceof ForbiddenError || (err as Error)?.name === "ForbiddenError") return FORBIDDEN;
    log("repo-token: github indisponible", err);
    return UNAVAILABLE;
  }
}
