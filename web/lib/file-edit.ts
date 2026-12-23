// Editing a text file in the reader: who may, and which files a text box can hold without damaging them.
// Importable on server and client.

export const MAX_EDIT_BYTES = 512 * 1024;

/** Labels of the conflict markers put in the text when two people changed the same lines. */
export const MINE_LABEL = "Your version";
export const THEIRS_LABEL = "Latest version";

/**
 * Whether someone with `role` on a file may edit it in the reader. `.permissions` and `.org/` have their
 * own editors, which check what they write. The server and the gateway check the rights again on save.
 */
export function canEditFile(role: string | undefined, path: string): boolean {
  if (role !== "write" && role !== "admin") return false;
  const parts = path.split("/");
  return parts[0] !== ".org" && parts.at(-1) !== ".permissions";
}

export type EditableText = { ok: true; /** With LF line endings. */ text: string; crlf: boolean } | { ok: false; reason: string };

export const toLf = (text: string) => text.replace(/\r\n/g, "\n");

/** The text to edit, or why saving it from a text box would change more than what the person typed. */
export function editableText(bytes: Uint8Array | null): EditableText {
  if (!bytes || bytes.length > MAX_EDIT_BYTES) return { ok: false, reason: "This file is too long to edit here (more than 512 KiB). Change it with Git." };
  let raw: string;
  try {
    raw = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return { ok: false, reason: "This file isn't UTF-8 text, so it can't be edited here." };
  }
  if (raw.includes("\u0000")) return { ok: false, reason: "This file isn't text, so it can't be edited here." };
  if (raw.startsWith("version https://git-lfs.github.com/spec/")) return { ok: false, reason: "This file is stored with Git LFS, so it can't be edited here." };
  const crlf = raw.includes("\r\n");
  // A text box turns every line ending into LF: mixed ones couldn't be put back.
  if (/\r(?!\n)/.test(raw) || (crlf && /(^|[^\r])\n/.test(raw))) return { ok: false, reason: "This file mixes several kinds of line endings, so it can't be edited here. Change it with Git." };
  return { ok: true, text: toLf(raw), crlf };
}

/** Conflict markers left to resolve. */
export const hasConflictMarkers = (text: string) => text.split("\n").some((l) => l === `<<<<<<< ${MINE_LABEL}` || l === `>>>>>>> ${THEIRS_LABEL}`);
