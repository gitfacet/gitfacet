// Saving a change to the directory of identities as one commit on the served branch, with the same
// compare-and-swap as folder access (permissions-save.ts): the commit sits on the exact head whose
// rights were checked, and the branch only moves if it still points there. Only a repository admin of
// that head may change the directory, like a push of `.org/` through the gateway.
import { directoryName, resolve, type RepoModel } from "./acl.ts";
import { applyChange, IDENTITIES_PATH, IdentityError, parseIdentities, USERS_PATH, type DirectoryChange, type DirectoryFile, type Identity, type IdentityRequest } from "./identities.ts";
import { CHANGED_MESSAGE, commitPreview, digestOf, type CommitPreview, type FileChange } from "./commit-preview.ts";
import { planRemoval, toPreview, type RemovalPreview } from "./identity-removal.ts";
import { classifyPushFailure, PUSH_FAILURE_TEXT, type PushFailure } from "./permissions-edit.ts";

export const MAX_ATTEMPTS = 3;

export type IdentityDeps = {
  loadHead(): Promise<{ sha: string; model: RepoModel }>;
  /** Raw text of a file at a commit. */
  readText(sha: string, path: string): Promise<string>;
  headSha(): Promise<string>;
  createCommit(
    parent: string,
    change: { files: { path: string; text: string | null }[]; message: string; author?: { name: string; email: string } },
  ): Promise<{ sha: string }>;
  compareAndSwap(before: string, after: string): Promise<void>;
  /** Thrown errors that carry an HTTP status from GitHub (0: unreachable). */
  statusOf(err: unknown): number | null;
};

export type IdentityReadDeps = Pick<IdentityDeps, "loadHead" | "readText" | "statusOf">;

export type Caller = { sub: string; emails: string[] };

export type Failure = { ok: false; status: number; error: string; message: string };
export type SaveOutcome = { ok: true; commitSha: string; attempts: number } | Failure;

const FAILURE_STATUS: Record<PushFailure, number> = { conflict: 409, moved: 409, protected: 409, no_write: 403, not_found: 404, unavailable: 503 };
const failure = (f: PushFailure): Failure => ({ ok: false, status: FAILURE_STATUS[f], error: f, message: PUSH_FAILURE_TEXT[f] });
const ERROR_STATUS: Record<IdentityError["code"], number> = { invalid: 422, exists: 409, not_found: 404, changed: 409, last_admin: 409, no_directory: 409 };
export const fromIdentityError = (e: IdentityError): Failure => ({ ok: false, status: ERROR_STATUS[e.code], error: e.code, message: e.message });

/** The directory at a head, as a file (`null` without one). */
export async function directoryAt(deps: Pick<IdentityDeps, "readText">, sha: string, model: RepoModel): Promise<DirectoryFile | null> {
  const path = model.org.directoryPath;
  return path ? { path, text: await deps.readText(sha, path) } : null;
}

/** Who the caller is in the directory of this head, and whether they are a repository admin. */
export function callerIn(model: RepoModel, caller: Caller): { me: string | null; superAdmin: boolean } {
  const me = directoryName(model.org, caller.sub, caller.emails);
  return { me, superAdmin: !!me && model.org.admins.includes(me) };
}

const NOT_IN_DIRECTORY: Failure = { ok: false, status: 403, error: "forbidden", message: "Your account isn't in this repository's directory, so it can't change it." };
const NOT_SUPER_ADMIN: Failure = { ok: false, status: 403, error: "forbidden", message: "Only repository admins (admin: true in the directory) can change identities." };

/**
 * May the caller see the directory: `.org/` is readable by whoever reads the repository root
 * (ADR-001), like a clone through the gateway. Workspace roles never widen it.
 */
export function mayReadDirectory(model: RepoModel, caller: Caller): boolean {
  const { me, superAdmin } = callerIn(model, caller);
  return !!me && (superAdmin || resolve(model, me, "", "dir").role !== "none");
}

/** Repository admin of this head, or the reason they can't change the directory. */
export function mayEditDirectory(model: RepoModel, caller: Caller): { ok: true; me: string } | Failure {
  const { me, superAdmin } = callerIn(model, caller);
  if (!me) return NOT_IN_DIRECTORY;
  if (!superAdmin) return NOT_SUPER_ADMIN;
  return { ok: true, me };
}

/**
 * May the caller mint a token for service account `name`: its owner (if any), or a repository admin. Returns the
 * machine id the token is for.
 */
export function mayMintToken(model: RepoModel, identities: Identity[], caller: Caller, name: string): { ok: true; machineId: string; me: string } | Failure {
  const { me, superAdmin } = callerIn(model, caller);
  if (!me) return NOT_IN_DIRECTORY;
  const target = identities.find((i) => i.name === name && i.type === "service");
  // Same answer for a missing account and one the caller can't use: nothing to learn from it.
  if (!target || !target.sub || (!superAdmin && target.owner !== me))
    return { ok: false, status: 404, error: "not_found", message: `No service account ${name} that you own.` };
  return { ok: true, machineId: target.sub, me };
}

/**
 * What removing `name` would change, for a repository admin of the head: the diff is repository content,
 * so nobody else gets it.
 */
export async function previewRemoval(deps: IdentityReadDeps, req: { name: string; caller: Caller }): Promise<{ ok: true; preview: RemovalPreview } | Failure> {
  try {
    const head = await deps.loadHead();
    const who = mayEditDirectory(head.model, req.caller);
    if (!who.ok) return who;
    const dir = await directoryAt(deps, head.sha, head.model);
    return { ok: true, preview: toPreview(await planRemoval((p) => deps.readText(head.sha, p), dir, head.model, req.name)) };
  } catch (err) {
    if (err instanceof IdentityError) return fromIdentityError(err);
    return fromGitHubError(deps, err);
  }
}

/** Stands for a service account's machine id in a preview: the real one is only made for the commit. */
const UNASSIGNED = "mch_assigned-on-commit";

/** What a person reviews for a change to the directory alone. */
function planChange(dir: DirectoryFile | null, change: DirectoryChange): { changes: FileChange[]; message: string } {
  const edit = applyChange(dir, change.action === "add_service" ? { ...change, sub: UNASSIGNED } : change);
  const after = edit.files.find((f) => f.path === IDENTITIES_PATH)!.text!;
  return { changes: [{ path: IDENTITIES_PATH, ...(dir!.path === USERS_PATH ? { from: USERS_PATH } : {}), before: dir!.text, after }], message: edit.message };
}

/** The commit a change would make, for a repository admin of the head, like `previewRemoval`. */
export async function previewIdentityChange(deps: IdentityReadDeps, req: { change: DirectoryChange; caller: Caller }): Promise<{ ok: true; preview: CommitPreview } | Failure> {
  try {
    const head = await deps.loadHead();
    const who = mayEditDirectory(head.model, req.caller);
    if (!who.ok) return who;
    const { changes, message } = planChange(await directoryAt(deps, head.sha, head.model), req.change);
    return { ok: true, preview: commitPreview(changes, message) };
  } catch (err) {
    if (err instanceof IdentityError) return fromIdentityError(err);
    return fromGitHubError(deps, err);
  }
}

/**
 * Commits a change. A removal clears every rule naming the person. `digest` is the one of the preview
 * that was reviewed (the routes require it): if the result would differ by now, nothing is written.
 */
export async function saveIdentityChange(
  deps: IdentityDeps,
  req: { change: DirectoryChange | Extract<IdentityRequest, { action: "remove" }>; caller: Caller; digest?: string },
): Promise<SaveOutcome> {
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt++) {
    let head: { sha: string; model: RepoModel };
    let dir: DirectoryFile | null;
    try {
      head = await deps.loadHead();
      dir = await directoryAt(deps, head.sha, head.model);
    } catch (err) {
      return fromGitHubError(deps, err);
    }

    // Rights and contents are checked on the exact commit the new commit will sit on.
    const who = mayEditDirectory(head.model, req.caller);
    if (!who.ok) return who;
    let edit;
    try {
      if (req.change.action === "remove") {
        const plan = await planRemoval((p) => deps.readText(head.sha, p), dir, head.model, req.change.name);
        if (plan.digest !== req.change.digest) throw new IdentityError("changed", CHANGED_MESSAGE);
        edit = plan.edit;
      } else {
        if (req.digest !== undefined) {
          const { changes, message } = planChange(dir, req.change);
          if (digestOf(changes, message) !== req.digest) throw new IdentityError("changed", CHANGED_MESSAGE);
        }
        edit = applyChange(dir, req.change);
      }
    } catch (err) {
      if (err instanceof IdentityError) return fromIdentityError(err);
      return fromGitHubError(deps, err);
    }
    const email = req.caller.emails[0];
    try {
      const commit = await deps.createCommit(head.sha, { ...edit, author: email ? { name: who.me, email } : undefined });
      await deps.compareAndSwap(head.sha, commit.sha);
      return { ok: true, commitSha: commit.sha, attempts: attempt };
    } catch (err) {
      if (deps.statusOf(err) === null) throw err;
      const now = await deps.headSha().catch(() => null);
      if (now && now !== head.sha) continue; // someone pushed in between: check again on the new head
      return fromGitHubError(deps, err);
    }
  }
  return failure("moved");
}

/** Identities of a head, for a caller allowed to read the directory (see `mayReadDirectory`). */
export async function identitiesAt(deps: Pick<IdentityDeps, "readText">, sha: string, model: RepoModel): Promise<Identity[]> {
  const dir = await directoryAt(deps, sha, model);
  return dir ? parseIdentities(dir.text) : [];
}

export function fromGitHubError(deps: Pick<IdentityDeps, "statusOf">, err: unknown): Failure {
  const status = deps.statusOf(err);
  if (status === null) throw err;
  return failure(status === 0 ? "unavailable" : classifyPushFailure(status, (err as Error).message));
}
