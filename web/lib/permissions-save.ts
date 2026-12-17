// Saving a folder's access as one commit on the served branch, with a compare-and-swap on the branch:
// the commit's parent is the exact head whose rights were checked, and the branch only moves if it
// still points there (like `git push --force-with-lease=main:<sha>`). If someone else pushed in
// between, everything is checked again on the new head; the save only stops when the .permissions
// file itself changed, or when the branch keeps moving.
import { dirChain, directoryName, resolve, rootAdmins, type PermFile, type RepoModel } from "./acl.ts";
import { CHANGED_MESSAGE, commitPreview, digestOf, type CommitPreview, type FileChange } from "./commit-preview.ts";
import {
  classifyPushFailure,
  commitMessage,
  EditError,
  parseDesired,
  PUSH_FAILURE_TEXT,
  renderPermissions,
  type PushFailure,
} from "./permissions-edit.ts";

export const MAX_ATTEMPTS = 3;

export type SaveDeps = {
  /** Head of the branch and the rights model at that commit. */
  loadHead(): Promise<{ sha: string; model: RepoModel }>;
  /** Current head sha only (cheap), used to tell a race from a refusal. */
  headSha(): Promise<string>;
  createCommit(parent: string, file: { path: string; text: string; message: string; author?: { name: string; email: string } }): Promise<{ sha: string }>;
  /** Moves the branch from `before` to `after`, failing if it no longer points to `before`. */
  compareAndSwap(before: string, after: string): Promise<void>;
  /** Thrown errors that carry an HTTP status from GitHub (0: unreachable). */
  statusOf(err: unknown): number | null;
};

export type SaveRequest = {
  dir: string;
  baseText: string | null;
  body: unknown; // { inherit, grants } as sent by the browser
  identity: { sub: string; emails: string[]; iss?: string };
  branch: string;
  /** Digest of the preview that was reviewed (the route requires it). */
  digest?: string;
};

type Failure = { ok: false; status: number; error: string; message: string };
export type SaveOutcome = { ok: true; commitSha: string; path: string; attempts: number; historyRewriteWarning?: string } | Failure;

export const HISTORY_REWRITE_WARNING =
  "This save closes a folder previously readable by @all. Members must re-fetch or re-clone after the history rewrite.";
export type PermissionPreview = CommitPreview & { historyRewriteWarning?: string };

const FAILURE_STATUS: Record<PushFailure, number> = { conflict: 409, moved: 409, protected: 409, no_write: 403, not_found: 404, unavailable: 503 };
const failure = (f: PushFailure): Failure => ({ ok: false, status: FAILURE_STATUS[f], error: f, message: PUSH_FAILURE_TEXT[f] });

function allReadsDir(perms: Record<string, PermFile>, dir: string): boolean {
  let readable = false;
  for (const d of dirChain(dir, "dir")) {
    const p = perms[d];
    if (!p) continue;
    if (!p.folder.inherit) readable = false;
    if (p.folder.grants.some((g) => g.principal === "@all")) readable = true;
  }
  return readable;
}

/** The commit for a folder's access at a head, or why this person can't make it. */
function planFolderAccess(model: RepoModel, req: SaveRequest): {
  ok: true;
  me: string;
  path: string;
  text: string;
  message: string;
  changes: FileChange[];
  historyRewriteWarning?: string;
} | Failure {
  const { dir, baseText, identity } = req;
  const path = dir ? `${dir}/.permissions` : ".permissions";
  // Rights and content are checked on the exact commit the new commit will sit on.
  const me = directoryName(model.org, identity.sub, identity.emails, identity.iss);
  if (!me) return { ok: false, status: 403, error: "forbidden", message: "Your account isn't in this repository's directory (.org/identities.yaml), so it has no rights to change." };
  if (dir !== "" && !model.entries.some((e) => e.path === dir && e.type === "dir"))
    return { ok: false, status: 404, error: "not_found", message: `The folder ${dir}/ no longer exists on ${req.branch}.` };
  if (resolve(model, me, dir, "dir").role !== "admin")
    return {
      ok: false,
      status: 403,
      error: "forbidden",
      message: `Only people with Full access on ${dir ? `${dir}/` : "the repository root"} can change who has access.`,
    };
  const perm = model.perms[dir];
  const currentText = perm?.text ?? null;
  if (currentText !== baseText) return failure("conflict");

  let text: string;
  let desired;
  let proposed: PermFile;
  try {
    desired = parseDesired(req.body, model.org);
    // Same rules as a push through the gateway (server/crates/acl/src/push_policy.rs).
    if (!desired.inherit && !desired.grants.some((g) => g.role === "admin"))
      throw new EditError("invalid", "A folder that doesn't inherit needs someone with Full access: repository admins don't see inside it.");
    proposed = { dir, path, version: 2, files: {}, errors: [], folder: { inherit: desired.inherit, grants: desired.grants.map((g) => ({ ...g, line: 0 })) } };
    if (dir === "" && rootAdmins(proposed, model.org.groups, model.org.directory ?? []).length === 0)
      throw new EditError("invalid", "Keep at least one person with Full access to the root folder: they are the repository admins.");
    text = renderPermissions(currentText, desired, dir === "");
  } catch (err) {
    if (err instanceof EditError) return { ok: false, status: err.code === "no_changes" ? 400 : 422, error: err.code, message: err.message };
    throw err;
  }

  const before = { inherit: perm?.folder.inherit ?? true, grants: perm?.folder.grants ?? [] };
  const message = commitMessage(path, before, desired, me);
  const hadAll = allReadsDir(model.perms, dir);
  const keepsAll = allReadsDir({ ...model.perms, [dir]: proposed }, dir);
  return {
    ok: true,
    me,
    path,
    text,
    message,
    changes: [{ path, before: currentText, after: text }],
    ...(hadAll && !keepsAll ? { historyRewriteWarning: HISTORY_REWRITE_WARNING } : {}),
  };
}

/** What saving would commit. The file is repository content: only someone who may change it gets the diff. */
export async function previewFolderAccess(deps: Pick<SaveDeps, "loadHead" | "statusOf">, req: SaveRequest): Promise<{ ok: true; preview: PermissionPreview } | Failure> {
  let head: { sha: string; model: RepoModel };
  try {
    head = await deps.loadHead();
  } catch (err) {
    return fromGitHubError(deps, err);
  }
  const plan = planFolderAccess(head.model, req);
  return plan.ok
    ? { ok: true, preview: { ...commitPreview(plan.changes, plan.message), ...(plan.historyRewriteWarning ? { historyRewriteWarning: plan.historyRewriteWarning } : {}) } }
    : plan;
}

export async function saveFolderAccess(deps: SaveDeps, req: SaveRequest): Promise<SaveOutcome> {
  const { identity } = req;
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt++) {
    let head: { sha: string; model: RepoModel };
    try {
      head = await deps.loadHead();
    } catch (err) {
      return fromGitHubError(deps, err);
    }

    // Rights and content are checked on the exact commit the new commit will sit on.
    const plan = planFolderAccess(head.model, req);
    if (!plan.ok) return plan;
    if (req.digest !== undefined && digestOf(plan.changes, plan.message) !== req.digest) return { ok: false, status: 409, error: "changed", message: CHANGED_MESSAGE };
    const { me, path, text, message, historyRewriteWarning } = plan;

    const email = identity.emails[0];
    try {
      const commit = await deps.createCommit(head.sha, {
        path,
        text,
        message,
        author: email ? { name: me, email } : undefined,
      });
      await deps.compareAndSwap(head.sha, commit.sha);
      return { ok: true, commitSha: commit.sha, path, attempts: attempt, ...(historyRewriteWarning ? { historyRewriteWarning } : {}) };
    } catch (err) {
      if (deps.statusOf(err) === null) throw err;
      // updateRefs doesn't document the error for a failed beforeOid: look at the branch instead.
      const now = await deps.headSha().catch(() => null);
      if (now && now !== head.sha) continue; // someone pushed in between: check again on the new head
      return fromGitHubError(deps, err);
    }
  }
  return failure("moved");
}

function fromGitHubError(deps: Pick<SaveDeps, "statusOf">, err: unknown): Failure {
  const status = deps.statusOf(err);
  if (status === null) throw err;
  return failure(status === 0 ? "unavailable" : classifyPushFailure(status, (err as Error).message));
}
