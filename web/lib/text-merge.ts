// Three-way merge of a text, with Git's own algorithm.
import { execFile } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { MINE_LABEL, THEIRS_LABEL } from "./file-edit.ts";

/** `text` holds conflict markers when `conflict` is true: both sides changed the same lines. */
export async function mergeText(base: string, mine: string, theirs: string): Promise<{ text: string; conflict: boolean }> {
  const dir = await mkdtemp(join(tmpdir(), "gitfacet-web-merge-"));
  try {
    await Promise.all([writeFile(join(dir, "mine"), mine), writeFile(join(dir, "base"), base), writeFile(join(dir, "theirs"), theirs)]);
    return await new Promise((done, reject) => {
      execFile(
        "git",
        ["-c", "merge.conflictStyle=merge", "merge-file", "-p", "-L", MINE_LABEL, "-L", "Original", "-L", THEIRS_LABEL, "mine", "base", "theirs"],
        { cwd: dir, maxBuffer: 8 * 1024 * 1024 },
        (err, stdout) => {
          // The exit code is the number of conflicts, at most 127; anything else is a failure.
          if (!err) done({ text: stdout, conflict: false });
          else if (typeof err.code === "number" && err.code > 0 && err.code <= 127) done({ text: stdout, conflict: true });
          else reject(new Error("text merge failed"));
        },
      );
    });
  } finally {
    await rm(dir, { recursive: true, force: true }).catch(() => undefined);
  }
}
