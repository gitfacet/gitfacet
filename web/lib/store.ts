// Control plane data access interface. Implemented in SQL by lib/server/store.ts,
// and in memory for tests.

import type { ClientSecretInfo, CredentialRecord } from "./client-credentials.ts";

export type InstallationStatus = "active" | "suspended" | "deleted";
export type StorageProvider = "byo_github" | "managed_github";
export type ProvisioningState = "provisioning" | "ready" | "failed";

export type InstallationRow = {
  installationId: number;
  workspaceId: string;
  orgId: string;
  accountId: number;
  accountLogin: string;
  accountType: "Organization" | "User";
  repositorySelection: "all" | "selected";
  htmlUrl: string;
  status: InstallationStatus;
  backupOnly?: boolean;
  lastSyncedAt: string | null;
  lastSyncError: string | null;
};

export type RepoRecord = {
  id: string;
  workspaceId: string;
  storageProvider?: StorageProvider;
  repoSlug?: string | null;
  installationId: number | null;
  githubRepo: string;
  githubRepoId: number | null;
  storageOrg?: string | null;
  storageInstallationId?: number | null;
  storageRepoName?: string | null;
  storageRepoId?: number | null;
  migratedFromGithubRepoId?: number | null;
  provisioningState?: ProvisioningState;
  provisioningError?: string | null;
  defaultBranch: string;
  private: boolean;
  enabled: boolean;
};

export type ServiceAccountKey = { machineId: string; workspaceId: string; repoId: string };

export type WorkspaceRow = { id: string; orgId: string; slug: string; name: string };

export type ByoMigrationCandidate = {
  repo: RepoRecord;
  workspace: WorkspaceRow;
  installationStatus: string | null;
  serviceAccountCount: number;
  existingManagedSlugs: string[];
};

export type NewInstallation = Omit<InstallationRow, "workspaceId" | "orgId" | "status" | "lastSyncedAt" | "lastSyncError"> & {
  installedByUserId: string;
  installedByGithubId: number;
  installedByGithubLogin: string;
};

export type RepoUpsert = { githubRepoId: number; githubRepo: string; defaultBranch: string; private: boolean };

export type DetachSecretInfo = { id: string; name: string; createdAt: string; lastUsedAt: string | null };

export type DetachServiceAccountImpact = {
  machineId: string;
  clientId: string;
  repoId: string;
  githubRepo: string;
  secrets: DetachSecretInfo[];
};

export type InstallationDetachImpact = {
  backupCount?: number;
  installationId: number;
  accountLogin: string;
  repos: { id: string; githubRepo: string; enabled: boolean }[];
  serviceAccounts: DetachServiceAccountImpact[];
};

export interface Store {
  withTransaction<T>(fn: (tx: Store) => Promise<T>): Promise<T>;

  // Workspaces
  getWorkspaceByOrg(orgId: string): Promise<WorkspaceRow | null>;
  /** Looks up a workspace by its URL slug. */
  getWorkspaceBySlug(slug: string): Promise<WorkspaceRow | null>;
  /** Creates or updates the workspace for the organization. */
  upsertWorkspace(orgId: string, slug: string, name: string): Promise<WorkspaceRow>;
  /** Renames the workspace and/or changes its URL. `slug_taken` if another workspace has the slug. */
  updateWorkspace(id: string, fields: { slug?: string; name?: string }): Promise<{ ok: true; workspace: WorkspaceRow } | { ok: false; error: "slug_taken" }>;

  // Installations
  getInstallation(installationId: number): Promise<InstallationRow | null>;
  getInstallationDetachImpact(installationId: number): Promise<InstallationDetachImpact | null>;
  listInstallations(workspaceId: string): Promise<InstallationRow[]>;
  /** Inserts, or updates if it already belongs to the same workspace. */
  linkInstallation(ws: WorkspaceRow, inst: NewInstallation): Promise<"ok" | "already_linked">;
  updateInstallation(
    installationId: number,
    fields: Partial<Pick<InstallationRow, "accountLogin" | "repositorySelection" | "htmlUrl" | "status">>,
  ): Promise<void>;
  setSyncResult(installationId: number, error: string | null): Promise<void>;
  /** `status = 'deleted'` and deletes its repositories (freeing the names). */
  markInstallationDeleted(installationId: number): Promise<void>;
  /** Detaches the installation from the organization (deletes row and repositories). */
  detachInstallation(installationId: number): Promise<void>;

  // Repositories
  listRepos(installationId: number): Promise<RepoRecord[]>;
  listWorkspaceRepos(workspaceId: string): Promise<RepoRecord[]>;
  getRepo(id: string): Promise<RepoRecord | null>;
  getManagedRepo(workspaceId: string, repoSlug: string): Promise<RepoRecord | null>;
  listByoRepos(filter?: { workspaceSlug?: string; githubRepo?: string }): Promise<ByoMigrationCandidate[]>;
  promoteByoRepoToManaged(input: {
    repoId: string;
    repoSlug: string;
    storageOrg: string;
    storageInstallationId: number;
    storageRepoName: string;
    storageRepoId: number;
    defaultBranch: string;
  }): Promise<RepoRecord | null>;
  createManagedRepoPlaceholder(input: { workspaceId: string; repoSlug: string; storageOrg: string; storageInstallationId: number; storageRepoName: string; defaultBranch?: string }): Promise<RepoRecord>;
  markManagedRepoProvisioning(id: string): Promise<RepoRecord | null>;
  markManagedRepoReady(id: string, input: { storageRepoId: number; defaultBranch: string }): Promise<RepoRecord | null>;
  markManagedRepoFailed(id: string, error: string): Promise<RepoRecord | null>;
  countManagedReposByShard(): Promise<Map<number, number>>;
  /** Creates or updates by `github_repo_id`. `conflict` if the name belongs to another installation. */
  upsertRepo(inst: InstallationRow, repo: RepoUpsert, enabledIfNew: boolean): Promise<"ok" | "conflict">;
  deleteRepos(ids: string[]): Promise<void>;
  setRepoEnabled(id: string, enabled: boolean): Promise<void>;

  // Service-account ownership
  registerServiceAccount(input: { machineId: string; workspaceId: string; repoId: string }): Promise<void>;
  ownsServiceAccount(input: { machineId: string; workspaceId: string; repoId: string }): Promise<boolean>;
  unregisterServiceAccount(input: { machineId: string; workspaceId: string; repoId: string }): Promise<void>;

  // Client credentials of service accounts (0004). Every method but the token-endpoint ones is
  // scoped to the account's workspace and repository.
  serviceAccountClientId(input: ServiceAccountKey): Promise<string | null>;
  listClientSecrets(input: ServiceAccountKey): Promise<ClientSecretInfo[]>;
  /** `null`: no such account in this repository; `"limit"`: it already has `max` secrets. */
  addClientSecret(
    input: ServiceAccountKey & { name: string; secretHash: string; createdBy: string; max: number },
  ): Promise<{ id: string; createdAt: string } | "limit" | null>;
  revokeClientSecret(input: ServiceAccountKey & { secretId: string }): Promise<boolean>;
  /** Token endpoint: the account behind a client ID, only if its repository is enabled and its installation active. */
  findClientCredential(clientId: string): Promise<CredentialRecord | null>;
  touchClientSecret(secretId: string): Promise<void>;

  // Webhooks
  /** `true` if the delivery is new. Also purges deliveries older than 7 days. */
  recordDelivery(id: string, event: string, action: string | null, installationId: number | null): Promise<boolean>;
}
