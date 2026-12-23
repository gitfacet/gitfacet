// Backup of one managed repository, for workspace admins of the active organization. The copy
// contains every file and the whole history of main, so being an admin is not enough: the caller
// must be able to read every path themselves, or a backup would be a way around .permissions.
import { z } from "zod";
import { resolve } from "./acl.ts";
import type { BackupStatus, OwnBackupInput, OwnBackupResult } from "./backup-store.ts";
import type { Destination } from "./github-backup.ts";
import { checkOrigin, isAdmin, type ApiResult, type OrgSession } from "./org.ts";
import type { AclSnapshot } from "./webhooks.ts";

/** Whether `person` can read every path of the default branch. Any doubt answers no. */
export function mayExport(acl: AclSnapshot | null, person: string | null): boolean {
  if (!acl || !person) return false;
  const { model } = acl;
  // A malformed file may have lost an `inherit: false`.
  if (Object.values(model.perms).some((p) => p.errors.length)) return false;
  return model.entries.every((e) => resolve(model, person, e.path, e.type).role !== "none");
}

export type DestinationChoice = { installationId: number; repoId: number; name: string };

export type BackupSettingsDeps = {
  session: OrgSession | null;
  appUrl?: string;
  /** A managed repository of the organization's workspace, or `null`. */
  repo(orgId: string, repoId: string): Promise<{ id: string; workspaceId: string } | null>;
  status(workspaceId: string, repoId: string): Promise<BackupStatus | null>;
  mayExport(repoId: string, userId: string): Promise<boolean>;
  /** An active installation of this workspace, or `null`. */
  installation(workspaceId: string, installationId: number): Promise<{ accountId: number } | null>;
  inspect(installationId: number, accountId: number, targetId: number): Promise<Destination>;
  configure(input: OwnBackupInput): Promise<OwnBackupResult>;
  /** Starts the copy that is due, without waiting for it. */
  start(repoId: string): void;
  remove(workspaceId: string, repoId: string): Promise<boolean>;
  retry(workspaceId: string, repoId: string): Promise<void>;
  /** The gateway forgets a destination it may have served. */
  forget(workspaceId: string, target: string): Promise<unknown>;
  audit(action: string, repoId: string, metadata?: Record<string, unknown>): Promise<unknown>;
};

const id = z.number().int().positive().max(Number.MAX_SAFE_INTEGER);
const putSchema = z.strictObject({ installation_id: id, repo_id: id, accept_full_copy: z.literal(true) });

const fail = (status: number, error: string): ApiResult => ({ status, body: { error } });

type Admin = { userId: string; repo: { id: string; workspaceId: string } };

async function guard(req: Request, repoId: string, deps: BackupSettingsDeps): Promise<Admin | ApiResult> {
  if (!checkOrigin(req.headers.get("origin"), deps.appUrl)) return fail(403, "bad_origin");
  if (!deps.session?.orgId) return fail(403, "forbidden");
  if (!isAdmin(deps.session)) return fail(403, "not_admin");
  const repo = z.uuid().safeParse(repoId).success ? await deps.repo(deps.session.orgId, repoId) : null;
  return repo ? { userId: deps.session.userId, repo } : fail(404, "not_found");
}

/** PUT chooses the destination, POST asks for another copy, DELETE stops the backup. */
export async function backupSettings(req: Request, repoId: string, deps: BackupSettingsDeps): Promise<ApiResult> {
  const admin = await guard(req, repoId, deps);
  if ("status" in admin) return admin;
  const { repo, userId } = admin;

  if (req.method === "DELETE") {
    const before = await deps.status(repo.workspaceId, repo.id);
    if (!(await deps.remove(repo.workspaceId, repo.id))) return fail(404, "not_found");
    await deps.audit("backup.removed", repo.id, before ? { target: before.target } : {});
    return { status: 200, body: { ok: true } };
  }
  if (req.method === "POST") {
    await deps.retry(repo.workspaceId, repo.id);
    deps.start(repo.id);
    return { status: 200, body: { ok: true } };
  }
  if (req.method !== "PUT") return fail(405, "method_not_allowed");

  const parsed = putSchema.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return fail(400, "invalid_request");
  const { installation_id: installationId, repo_id: targetId } = parsed.data;
  if (!(await deps.mayExport(repo.id, userId))) return fail(403, "restricted_files");
  const installation = await deps.installation(repo.workspaceId, installationId);
  if (!installation) return fail(404, "destination_not_found");
  const target = await deps.inspect(installationId, installation.accountId, targetId);
  if ("error" in target) return fail(target.error === "not_found" ? 404 : 409, `destination_${target.error}`);
  const result = await deps.configure({ workspaceId: repo.workspaceId, repoId: repo.id, installationId, targetId, target: target.name, userId });
  if (result !== "ok") return fail(409, result);
  await deps.forget(repo.workspaceId, target.name).catch(() => undefined);
  await deps.audit("backup.configured", repo.id, { target: target.name });
  deps.start(repo.id);
  return { status: 201, body: { target: target.name } };
}

const mainChangeSchema = z.object({
  workspace: z.uuid(),
  repo: z.string().min(1),
  iss: z.string(),
  request: z.object({ trigger_event: z.literal("push:main"), head_sha: z.string().regex(/^[0-9a-f]{40}$/) }),
});

/** The change of main the gateway reports to the CI dispatch route. Lenient on the rest: a push CI refuses for its size is still backed up. */
export function mainChange(body: unknown, issuer: string): { workspaceId: string; repo: string; head: string } | null {
  const parsed = mainChangeSchema.safeParse(body);
  if (!parsed.success || parsed.data.iss !== issuer) return null;
  return { workspaceId: parsed.data.workspace, repo: parsed.data.repo, head: parsed.data.request.head_sha };
}
