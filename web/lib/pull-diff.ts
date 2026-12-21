export function diffLines(diff: string) {
  let old = 0,
    next = 0,
    inHunk = false;
  return diff.split("\n").map((content) => {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(content);
    if (hunk) {
      old = Number(hunk[1]);
      next = Number(hunk[2]);
      inHunk = true;
    } else if (inHunk) {
      if (content.startsWith("-")) return { content, old: old++ };
      if (content.startsWith("+")) return { content, new: next++ };
      if (content.startsWith(" ")) return { content, old: old++, new: next++ };
    }
    return { content };
  });
}
