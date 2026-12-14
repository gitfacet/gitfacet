// A small line diff (longest common subsequence) with a few lines of context, for previews of YAML files.

/** `gap`: unchanged lines left out between two hunks. */
export type DiffLine = { kind: "same" | "add" | "del" | "gap"; text: string };

/** One file of a diff. `hidden`: changed lines left out because the reader has no access to them. */
export type FileDiff = { path: string; from?: string; created?: boolean; lines: DiffLine[]; hidden?: number };

/**
 * A diff for someone who can't read the file: only added lines accepted by `mine` are kept. Everything
 * else becomes a gap, and changed lines among it are counted, not shown.
 */
export function ownLinesDiff(before: string, after: string, mine: (line: string) => boolean): Pick<FileDiff, "lines" | "hidden"> {
  const lines: DiffLine[] = [];
  let hidden = 0;
  for (const l of lineDiff(before, after)) {
    if (l.kind === "add" && mine(l.text)) lines.push(l);
    else {
      if (l.kind === "add" || l.kind === "del") hidden++;
      if (lines.at(-1)?.kind !== "gap") lines.push({ kind: "gap", text: "" });
    }
  }
  return { lines, hidden };
}

function split(text: string): string[] {
  const lines = text.split("\n");
  if (lines.at(-1) === "") lines.pop();
  return lines;
}

export function lineDiff(before: string, after: string, context = 3): DiffLine[] {
  const a = split(before);
  const b = split(after);
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let end = 0;
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const x = a.slice(start, a.length - end);
  const y = b.slice(start, b.length - end);

  const lcs = Array.from({ length: x.length + 1 }, () => new Uint32Array(y.length + 1));
  for (let i = x.length - 1; i >= 0; i--) for (let j = y.length - 1; j >= 0; j--) lcs[i][j] = x[i] === y[j] ? lcs[i + 1][j + 1] + 1 : Math.max(lcs[i + 1][j], lcs[i][j + 1]);

  const all: DiffLine[] = a.slice(0, start).map((text) => ({ kind: "same", text }));
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && x[i] === y[j]) {
      all.push({ kind: "same", text: x[i++] });
      j++;
    } else if (j >= y.length || (i < x.length && lcs[i + 1][j] >= lcs[i][j + 1])) all.push({ kind: "del", text: x[i++] });
    else all.push({ kind: "add", text: y[j++] });
  }
  all.push(...a.slice(a.length - end).map((text): DiffLine => ({ kind: "same", text })));

  const near = all.map((_, n) => all.slice(Math.max(0, n - context), n + context + 1).some((l) => l.kind !== "same"));
  const out: DiffLine[] = [];
  all.forEach((l, n) => {
    if (near[n]) out.push(l);
    else if (out.at(-1)?.kind !== "gap") out.push({ kind: "gap", text: "" });
  });
  return out.some((l) => l.kind === "add" || l.kind === "del") ? out : [];
}
