// Interface d'accès aux données du plan de contrôle. Implémentée en SQL par lib/server/store.ts,
// et en mémoire par les tests.

export type InstallationStatus = "active" | "suspended" | "deleted";

export type InstallationRow = {
  installationId: number;
  workspaceId: string;
  clerkOrgId: string;
  accountId: number;
  accountLogin: string;
  accountType: "Organization" | "User";
  repositorySelection: "all" | "selected";
  htmlUrl: string;
  status: InstallationStatus;
  lastSyncedAt: string | null;
  lastSyncError: string | null;
};

export type RepoRecord = {
  id: string;
  workspaceId: string;
  installationId: number;
  githubRepo: string;
  githubRepoId: number;
  defaultBranch: string;
  private: boolean;
  enabled: boolean;
};

export type WorkspaceRow = { id: string; clerkOrgId: string; slug: string; name: string };

export type NewInstallation = Omit<InstallationRow, "workspaceId" | "clerkOrgId" | "status" | "lastSyncedAt" | "lastSyncError"> & {
  installedByUserId: string;
  installedByGithubId: number;
  installedByGithubLogin: string;
};

export type RepoUpsert = { githubRepoId: number; githubRepo: string; defaultBranch: string; private: boolean };

export interface Store {
  withTransaction<T>(fn: (tx: Store) => Promise<T>): Promise<T>;

  // Espaces de travail
  getWorkspaceByOrg(clerkOrgId: string): Promise<WorkspaceRow | null>;
  /** Crée ou met à jour l'espace de travail de l'organisation Clerk. */
  getWorkspaceBySlug(slug: string): Promise<WorkspaceRow | null>;
  upsertWorkspace(clerkOrgId: string, slug: string, name: string): Promise<WorkspaceRow>;
  /** Renames the workspace and/or changes its URL. `slug_taken` if another workspace has the slug. */
  updateWorkspace(id: string, fields: { slug?: string; name?: string }): Promise<{ ok: true; workspace: WorkspaceRow } | { ok: false; error: "slug_taken" }>;

  // Installations
  getInstallation(installationId: number): Promise<InstallationRow | null>;
  listInstallations(workspaceId: string): Promise<InstallationRow[]>;
  /** Insère, ou met à jour si elle appartient déjà au même espace de travail. */
  linkInstallation(ws: WorkspaceRow, inst: NewInstallation): Promise<"ok" | "already_linked">;
  updateInstallation(
    installationId: number,
    fields: Partial<Pick<InstallationRow, "accountLogin" | "repositorySelection" | "htmlUrl" | "status">>,
  ): Promise<void>;
  setSyncResult(installationId: number, error: string | null): Promise<void>;
  /** `status = 'deleted'` et suppression de ses dépôts (le nom redevient libre). */
  markInstallationDeleted(installationId: number): Promise<void>;
  /** Détache l'installation de l'organisation (ligne et dépôts supprimés). */
  detachInstallation(installationId: number): Promise<void>;

  // Dépôts
  listRepos(installationId: number): Promise<RepoRecord[]>;
  listWorkspaceRepos(workspaceId: string): Promise<RepoRecord[]>;
  getRepo(id: string): Promise<RepoRecord | null>;
  /** Crée ou met à jour par `github_repo_id`. `conflict` si le nom appartient à une autre installation. */
  upsertRepo(inst: InstallationRow, repo: RepoUpsert, enabledIfNew: boolean): Promise<"ok" | "conflict">;
  deleteRepos(ids: string[]): Promise<void>;
  setRepoEnabled(id: string, enabled: boolean): Promise<void>;

  // Webhooks
  /** `true` si la livraison est nouvelle. Supprime au passage celles de plus de 7 jours. */
  recordDelivery(id: string, event: string, action: string | null, installationId: number | null): Promise<boolean>;
}
