// Saving a file edited in the reader as one commit on the served branch. Nobody's work is overwritten:
// - someone pushed other files meanwhile: the commit goes on top of theirs;
// - someone changed other lines of this file: both changes are combined, and the person reviews the
//   result before it is committed;
// - someone changed the same lines: nothing is written, and the person gets both versions to sort out.
// The caller's rights and the file are read again, through the caller's own facet, on every attempt.
import { CHANGED_MESSAGE, commitPreview, digestOf, type CommitPreview, type FileChange } from "./commit-preview.ts";
import { canEditFile, editableText, MAX_EDIT_BYTES, toLf } from "./file-edit.ts";
import { classifyPushFailure, PUSH_FAILURE_TEXT } from "./permissions-edit.ts";
import { mergeText } from "./text-merge.ts";

export const MAX_ATTEMPTS = 3;
export const MAX_MESSAGE = 2000;

/** A file as its reader gets it. `bytes` is `null` when it is too large to be read here. */
export type OwnFile = { me: string; role: string | undefined; blobSha: string; bytes: Uint8Array | null };

export type FileSaveDeps = {
  /** The file with the caller's own rights, or `null` when it doesn't exist or they can't read it. */
  load(): Promise<OwnFile | null>;
  headSha(): Promise<string>;
  /** Commits on `parent` and pushes, refusing (409) when the branch moved or the file is no longer `blob`. */
  commit(parent: string, change: { files: { path: string; text: string; blob: string }[]; message: string; author?: { name: string; email: string } }): Promise<{ sha: string }>;
  /** HTTP status carried by an error of the gateway, or `null`. */
  statusOf(err: unknown): number | null;
};

export type FileSaveRequest = { path: string; /** The text the person started from. */ baseText: string; text: string; message: string };

/** `current` and `merged` (with conflict markers) come with a `conflict`. */
export type FileSaveFailure = { ok: false; status: number; error: string; message: string; current?: string; merged?: string };
/** `merged`: someone else changed this file too, and their changes are kept. */
export type FilePreview = CommitPreview & { merged: boolean };

const fail = (status: number, error: string, message: string): FileSaveFailure => ({ ok: false, status, error, message });
const notFound = () => fail(404, "not_found", "This file no longer exists on the branch, or you can't read it any more. Copy your text before leaving this page.");

export function parseFileSave(body: unknown): FileSaveRequest | null {
  const b = body as Partial<Record<keyof FileSaveRequest, unknown>> | null;
  if (typeof b?.path !== "string" || typeof b.baseText !== "string" || typeof b.text !== "string") return null;
  if (b.path === "" || b.path.length > 1024 || b.path.split("/").some((s) => s === "" || s === "." || s === "..")) return null;
  if (b.message !== undefined && typeof b.message !== "string") return null;
  const message = (b.message ?? "").replaceAll("\u0000", "").trim();
  if (message.length > MAX_MESSAGE) return null;
  return { path: b.path, baseText: toLf(b.baseText), text: toLf(b.text), message: message || `Update ${b.path}` };
}

type Plan = { ok: true; file: OwnFile; text: string; changes: FileChange[]; merged: boolean };

async function plan(file: OwnFile | null, req: FileSaveRequest): Promise<Plan | FileSaveFailure> {
  if (!file) return notFound();
  if (!canEditFile(file.role, req.path)) return fail(403, "forbidden", "You can read this file, but not change it.");
  const current = editableText(file.bytes);
  if (!current.ok) return fail(422, "unsupported", current.reason);
  if (Buffer.byteLength(req.text) > MAX_EDIT_BYTES || Buffer.byteLength(req.baseText) > MAX_EDIT_BYTES) return fail(422, "too_large", "The text is too long to save here (more than 512 KiB).");
  if (req.text.includes("\u0000")) return fail(422, "invalid", "The text contains a character that can't be saved.");
  if (req.text === req.baseText) return fail(400, "no_changes", "There is nothing to save.");

  let after = req.text;
  const moved = current.text !== req.baseText;
  if (moved && after !== current.text) {
    const result = await mergeText(req.baseText, req.text, current.text);
    if (result.conflict)
      return { ...fail(409, "conflict", "Someone else changed the same lines since you opened this file. Nothing was saved."), current: current.text, merged: result.text };
    after = result.text;
  }
  // Also what a retry finds when the first try was written but its answer got lost.
  if (after === current.text) return fail(409, "already_saved", "The branch already has this text.");
  return {
    ok: true,
    file,
    text: current.crlf ? after.replaceAll("\n", "\r\n") : after,
    changes: [{ path: req.path, before: current.text, after }],
    merged: moved,
  };
}

/** What saving would commit. */
export async function previewFileSave(deps: Pick<FileSaveDeps, "load">, req: FileSaveRequest): Promise<{ ok: true; preview: FilePreview } | FileSaveFailure> {
  const p = await plan(await deps.load(), req);
  return p.ok ? { ok: true, preview: { ...commitPreview(p.changes, req.message), merged: p.merged } } : p;
}

/** Commits what was reviewed (`digest`), or nothing. */
export async function saveFile(deps: FileSaveDeps, req: FileSaveRequest & { digest: string; email?: string }): Promise<{ ok: true; commitSha: string } | FileSaveFailure> {
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt++) {
    const head = await deps.headSha();
    const p = await plan(await deps.load(), req);
    if (!p.ok) return p;
    if (digestOf(p.changes, req.message) !== req.digest) return fail(409, "changed", CHANGED_MESSAGE);
    try {
      const { sha } = await deps.commit(head, {
        files: [{ path: req.path, text: p.text, blob: p.file.blobSha }],
        message: req.message,
        author: req.email ? { name: p.file.me, email: req.email } : undefined,
      });
      return { ok: true, commitSha: sha };
    } catch (err) {
      const status = deps.statusOf(err);
      if (status === null) throw err;
      const kind = classifyPushFailure(status, (err as Error).message);
      if (kind === "conflict") continue; // someone pushed in between: check everything again
      if (kind === "protected") return fail(409, kind, "The branch is protected on GitHub, so GitFacet can't commit to it directly. Allow the GitFacet app to bypass the rule, or change the file through a pull request.");
      if (kind === "no_write") return fail(403, kind, "The change was refused: your access may have changed since you opened this file, or GitFacet can't write to the repository.");
      return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
    }
  }
  return fail(409, "moved", PUSH_FAILURE_TEXT.moved);
}
