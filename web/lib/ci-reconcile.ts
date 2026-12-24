import { sha256 } from "@noble/hashes/sha2.js";
import type { RepoModel } from "./acl.ts";
import { parsePermissions } from "./parse.ts";

export type OrphanRow = { runnerRepo: string; nameDigest: string; firstOrphanedAt: number };
export type RunnerTarget = { org: string; installationId: number; repoName: string };
export type ReconcileBackend = {
  listSecrets(target: RunnerTarget, pageSize: number): Promise<string[] | { names: string[]; truncated?: boolean }>;
  deleteSecret(target: RunnerTarget, name: string): Promise<void>;
  getOrphan(runnerRepo: string, digest: string): Promise<OrphanRow | null>;
  recordOrphan(row: OrphanRow): Promise<void>;
  clearOrphan(runnerRepo: string, digest: string): Promise<void>;
};

export type ReconcileOptions = {
  now?: number;
  gracePeriodMs?: number;
  pageSize?: number;
  maxDeletes?: number;
  maxWork?: number;
};

export function orphanNameDigest(runnerRepo: string, secretName: string): string {
  return Array.from(sha256(new TextEncoder().encode(`${runnerRepo}\0${secretName}`)), (b) => b.toString(16).padStart(2, "0")).join("");
}

export const DEFAULT_RECONCILE_WORK = 100;
export const MAX_RECONCILE_WORK = 500;

export function clampReconcileWork(value: number | undefined): number {
  const raw = typeof value === "number" && Number.isFinite(value) ? Math.trunc(value) : DEFAULT_RECONCILE_WORK;
  return Math.min(MAX_RECONCILE_WORK, Math.max(1, raw));
}

export function clampReconcileDeletes(value: number | undefined, maxWork: number): number {
  const raw = typeof value === "number" && Number.isFinite(value) ? Math.trunc(value) : maxWork;
  return Math.min(maxWork, Math.max(0, raw));
}

/**
 * False when a `.permissions` file is malformed. Such a file is read as if it declared nothing, so
 * a sweep would count its secrets as orphans and delete them after the grace period.
 */
export function declarationsReadable(model: Pick<RepoModel, "perms">): boolean {
  return Object.values(model.perms).every((file) => !parsePermissions(file.dir, file.path, file.text ?? "").errors.length);
}

/** Deletes only long-lived undeclared secrets, with a bounded amount of work per sweep. */
export async function reconcileRunnerSecrets(
  backend: ReconcileBackend,
  target: RunnerTarget,
  declaredNames: Iterable<string>,
  options: ReconcileOptions = {},
): Promise<{ inspected: number; recorded: number; deleted: number; cleared: number; remaining: number; truncated: boolean }> {
  const pageSize = Math.min(100, Math.max(1, Math.trunc(options.pageSize ?? 100)));
  const maxWork = clampReconcileWork(options.maxWork);
  const maxDeletes = clampReconcileDeletes(options.maxDeletes, maxWork);
  const grace = Math.max(0, options.gracePeriodMs ?? 7 * 24 * 60 * 60 * 1000);
  const now = options.now ?? Date.now();
  const declared = new Set(declaredNames);
  const runnerRepo = target.repoName;
  const listed = await backend.listSecrets(target, pageSize);
  const names = Array.isArray(listed) ? listed : listed.names;
  const pageTruncated = !Array.isArray(listed) && listed.truncated === true;
  let inspected = 0, recorded = 0, deleted = 0, cleared = 0;
  for (const name of names) {
    if (inspected >= maxWork) break;
    inspected += 1;
    const digest = orphanNameDigest(runnerRepo, name);
    if (declared.has(name)) {
      if (await backend.getOrphan(runnerRepo, digest)) {
        await backend.clearOrphan(runnerRepo, digest);
        cleared += 1;
      }
      continue;
    }
    const existing = await backend.getOrphan(runnerRepo, digest);
    if (!existing) {
      await backend.recordOrphan({ runnerRepo, nameDigest: digest, firstOrphanedAt: now });
      recorded += 1;
      continue;
    }
    if (now - existing.firstOrphanedAt >= grace && deleted < maxDeletes) {
      await backend.deleteSecret(target, name);
      await backend.clearOrphan(runnerRepo, digest);
      deleted += 1;
    }
  }
  return { inspected, recorded, deleted, cleared, remaining: Math.max(0, names.length - deleted), truncated: pageTruncated || inspected < names.length };
}
