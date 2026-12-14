// What the app is about to commit to a repository, for review. Every change made from the app goes
// through it: the person sees the diff, and the commit carries the digest of what they saw, so what is
// written is what was reviewed. A diff is repository content: whoever builds one checks the caller first.
import { createHash } from "node:crypto";
import { lineDiff, type FileDiff } from "./line-diff.ts";

/** `before` is `null` for a new file. */
export type FileChange = { path: string; from?: string; before: string | null; after: string };

export type CommitPreview = { files: FileDiff[]; message: string; digest: string };

export const CHANGED_MESSAGE = "The repository changed since you opened this. Review the new changes, then commit again.";

export const digestOf = (changes: FileChange[], message: string) => createHash("sha256").update(JSON.stringify([changes, message])).digest("hex");

export const commitPreview = (changes: FileChange[], message: string, digest = digestOf(changes, message)): CommitPreview => ({
  files: changes.map((c) => ({ path: c.path, ...(c.from ? { from: c.from } : {}), ...(c.before === null ? { created: true } : {}), lines: lineDiff(c.before ?? "", c.after) })),
  message,
  digest,
});

/** The digest sent with a commit, or `null` when nothing was reviewed. */
export function reviewedDigest(body: unknown): string | null {
  const digest = (body as { digest?: unknown } | null)?.digest;
  return typeof digest === "string" && /^[0-9a-f]{64}$/.test(digest) ? digest : null;
}
