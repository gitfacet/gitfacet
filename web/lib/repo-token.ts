// Résolution « utilisateur + dépôt GitHub → jeton d'accès au dépôt ».
// Appelée uniquement par la passerelle (ClerkDbWorkspaceResolver), jamais par un navigateur.
// Les dépendances sont injectées pour tester la logique sans Clerk ni Neon.

export type Workspace = {
  id: string;
  clerkOrgId: string;
  slug: string;
  githubRepo: string;
  githubAppInstallationId: number | null;
};

export type RepoTokenDeps = {
  findWorkspaceByRepo(repo: string): Promise<Workspace | null>;
  isOrgMember(clerkOrgId: string, userId: string): Promise<boolean>;
  /** Jeton GitHub pour le dépôt ; `null` quand aucun n'est nécessaire (dépôt public). */
  getRepoToken(ws: Workspace): Promise<string | null>;
};

export type RepoTokenResult =
  | { status: 200; body: { workspace_id: string; workspace_slug: string; repo: string; token: string | null } }
  | { status: 400; body: { error: "invalid_request"; detail: string } }
  | { status: 403; body: { error: "forbidden" } };

const REPO_RE = /^[a-z0-9_.-]+\/[a-z0-9_.-]+$/;
const USER_RE = /^user_[A-Za-z0-9]+$/;

/** "Owner/Name", "owner/name.git", "https://github.com/owner/name" → "owner/name". */
export function normalizeRepo(input: string): string | null {
  let s = input.trim().toLowerCase();
  s = s.replace(/^https?:\/\/github\.com\//, "").replace(/\.git$/, "").replace(/\/+$/, "");
  return REPO_RE.test(s) ? s : null;
}

export async function resolveRepoToken(
  input: { user_id?: unknown; repo?: unknown },
  deps: RepoTokenDeps,
): Promise<RepoTokenResult> {
  const { user_id: userId, repo: rawRepo } = input;
  if (typeof userId !== "string" || !USER_RE.test(userId)) {
    return { status: 400, body: { error: "invalid_request", detail: "user_id must be a Clerk user id (user_...)" } };
  }
  const repo = typeof rawRepo === "string" ? normalizeRepo(rawRepo) : null;
  if (!repo) {
    return { status: 400, body: { error: "invalid_request", detail: "repo must be 'owner/name'" } };
  }

  // Dépôt inconnu et utilisateur non membre renvoient la même réponse :
  // l'appelant ne doit pas pouvoir sonder quels dépôts sont enregistrés.
  const ws = await deps.findWorkspaceByRepo(repo);
  if (!ws || !(await deps.isOrgMember(ws.clerkOrgId, userId))) {
    return { status: 403, body: { error: "forbidden" } };
  }

  const token = await deps.getRepoToken(ws);
  return { status: 200, body: { workspace_id: ws.id, workspace_slug: ws.slug, repo, token } };
}
