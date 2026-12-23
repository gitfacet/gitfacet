// Read-only view of a repository, filtered by the signed-in person's rights (zero dependencies,
// importable on server and client). The tree only holds what `visibilityMap` lets them see: files
// they can read, and the folders leading to them.
import { IDENTITIES_PATH, USERS_PATH } from "./identities.ts";
import { baseName, directoryName, parentDir, resolve, visibilityMap, type RepoModel } from "./acl.ts";
import { isValidRepo } from "./repo-token.ts";
import type { RepoRecord } from "./store.ts";

export type ReaderNode = { path: string; name: string; type: "file" | "dir"; children?: ReaderNode[] };

const README = /^readme(\.(md|markdown|mdx|txt))?$/i;
export const isMarkdown = (path: string) => /\.(md|markdown|mdx)$/i.test(path);

export const isPdf = (path: string) => /\.pdf$/i.test(path);

/** Sort like a document outline: folders first, then files, by name (case-insensitive). */
function byOutline(a: ReaderNode, b: ReaderNode) {
  if (a.type !== b.type) return a.type === "dir" ? -1 : 1;
  return a.name.localeCompare(b.name, undefined, { sensitivity: "base", numeric: true });
}

/** The tree `user` may see: readable files and the folders leading to them, rooted at "". */
export function visibleTree(model: RepoModel, user: string): ReaderNode {
  const vis = visibilityMap(model, user);
  const root: ReaderNode = { path: "", name: "", type: "dir", children: [] };
  const dirs = new Map<string, ReaderNode>([["", root]]);
  const entries = model.entries
    .filter((e) => e.path !== "" && (vis.get(e.path)?.vis ?? "hidden") !== "hidden")
    .sort((a, b) => a.path.split("/").length - b.path.split("/").length);
  for (const e of entries) {
    const parent = dirs.get(parentDir(e.path));
    if (!parent) continue; // a parent the user can't see (can't happen with visibilityMap, kept defensive)
    const node: ReaderNode = { path: e.path, name: baseName(e.path), type: e.type, ...(e.type === "dir" ? { children: [] } : {}) };
    parent.children!.push(node);
    if (e.type === "dir") dirs.set(e.path, node);
  }
  for (const d of dirs.values()) d.children!.sort(byOutline);
  return root;
}

/** Builds a tree from entries already filtered by the native gateway facet. */
export function treeFromEntries(entries: RepoModel["entries"]): ReaderNode {
  const root: ReaderNode = { path: "", name: "", type: "dir", children: [] };
  const dirs = new Map<string, ReaderNode>([["", root]]);
  for (const e of entries.filter((entry) => entry.path !== "").sort((a, b) => a.path.split("/").length - b.path.split("/").length || a.path.localeCompare(b.path))) {
    const parent = dirs.get(parentDir(e.path));
    if (!parent) continue;
    const node: ReaderNode = { path: e.path, name: baseName(e.path), type: e.type, ...(e.type === "dir" ? { children: [] } : {}) };
    parent.children!.push(node);
    if (e.type === "dir") dirs.set(e.path, node);
  }
  for (const dir of dirs.values()) dir.children!.sort(byOutline);
  return root;
}

/** Node at `path` in a visible tree, or `null` if the user can't see it. */
export function findNode(root: ReaderNode, path: string): ReaderNode | null {
  if (path === "") return root;
  let cur: ReaderNode | undefined = root;
  const parts = path.split("/");
  for (let i = 0; i < parts.length && cur; i++) {
    const p = parts.slice(0, i + 1).join("/");
    cur = cur.children?.find((c) => c.path === p);
  }
  return cur ?? null;
}

/** The repository's directory of identities, if the reader sees it: an unseen one isn't named. */
export function directoryFile(tree: ReaderNode): string | undefined {
  return [IDENTITIES_PATH, USERS_PATH].find((p) => findNode(tree, p));
}

/** Whether `user` may read the contents of file `path` (at least `read`). */
export function canReadFile(model: RepoModel, user: string, path: string, facetRoles?: Record<string, string>): boolean {
  if (facetRoles && path in facetRoles) return facetRoles[path] !== "none";
  return resolve(model, user, path, "file").role !== "none";
}

/**
 * The node the reader page shows for `path`, or `null` when it answers "No page here". A path
 * that does not exist and a path hidden by `user`'s rights get the same answer, whatever their
 * extension.
 */
export function pageNode(tree: ReaderNode, model: RepoModel, user: string, path: string, facetRoles?: Record<string, string>): ReaderNode | null {
  const node = findNode(tree, path);
  if (!node || (node.type === "file" && !canReadFile(model, user, path, facetRoles))) return null;
  return node;
}

/** README of a folder node, if one is visible. */
export function readmeOf(dir: ReaderNode): ReaderNode | null {
  const files = (dir.children ?? []).filter((c) => c.type === "file" && README.test(c.name));
  return files.find((f) => isMarkdown(f.name)) ?? files[0] ?? null;
}

/** A repository path made of safe segments (no empty, "." or ".." segment). */
export function isSafePath(path: string): boolean {
  if (path === "") return true;
  return path.length <= 1024 && path.split("/").every((s) => s !== "" && s !== "." && s !== "..");
}

/** Resolves a relative link found in `fromFile` to a repository path, or `null` if it leaves the repo. */
export function resolveRelative(fromFile: string, href: string): string | null {
  const target = href.split("#")[0].split("?")[0];
  if (!target) return null;
  const parts = target.startsWith("/") ? [] : parentDir(fromFile).split("/").filter(Boolean);
  for (const seg of target.split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (parts.length === 0) return null;
      parts.pop();
    } else {
      try {
        parts.push(decodeURIComponent(seg));
      } catch {
        parts.push(seg);
      }
    }
  }
  return parts.join("/");
}

/** Title of a page: the first level-1 heading of a markdown file, else its name without extension. */
export function pageTitle(path: string, text?: string): string {
  if (text && isMarkdown(path)) {
    const m = /^#\s+(.+?)\s*#*\s*$/m.exec(stripFrontMatter(text));
    if (m) return m[1];
  }
  if (path === "") return "";
  const name = baseName(path);
  return isMarkdown(name) ? name.replace(/\.[^.]+$/, "") : name;
}

export function stripFrontMatter(text: string): string {
  return text.replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n?/, "");
}

/** Text that is likely binary (a NUL byte in the first 8 KiB). */
export function looksBinary(text: string): boolean {
  return text.slice(0, 8192).includes("\u0000");
}

/* ─────────────────────────── markdown (CommonMark subset) ─────────────────────────── */

export type Inline =
  | { t: "text"; v: string }
  | { t: "code"; v: string }
  | { t: "strong" | "em" | "del"; c: Inline[] }
  | { t: "link"; href: string; c: Inline[] }
  | { t: "image"; src: string; alt: string }
  | { t: "br" };

export type Block =
  | { t: "heading"; level: number; c: Inline[]; id: string }
  | { t: "p"; c: Inline[] }
  | { t: "code"; lang: string; v: string }
  | { t: "quote"; c: Block[] }
  | { t: "list"; ordered: boolean; start: number; items: { task: boolean | null; c: Block[] }[] }
  | { t: "table"; align: ("left" | "center" | "right" | null)[]; head: Inline[][]; rows: Inline[][][] }
  | { t: "hr" };

export function slugify(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s-]/gu, "")
    .trim()
    .replace(/\s+/g, "-");
}

const inlineText = (c: Inline[]): string =>
  c.map((i) => ("v" in i ? i.v : "c" in i ? inlineText(i.c) : i.t === "image" ? i.alt : "")).join("");

const isBlank = (l: string) => /^\s*$/.test(l);
const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)/;
const HEADING = /^ {0,3}(#{1,6})(?:\s+(.*?))?\s*#*\s*$/;
const HR = /^ {0,3}([-*_])(\s*\1){2,}\s*$/;
const QUOTE = /^ {0,3}>\s?/;
const LIST = /^( {0,3})([-*+]|\d{1,9}[.)])(\s+|$)/;
const TABLE_SEP = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

function splitRow(line: string): string[] {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  if (s.endsWith("|") && !s.endsWith("\\|")) s = s.slice(0, -1);
  const cells: string[] = [];
  let cur = "";
  for (let i = 0; i < s.length; i++) {
    if (s[i] === "\\" && s[i + 1] === "|") {
      cur += "|";
      i++;
    } else if (s[i] === "|") {
      cells.push(cur.trim());
      cur = "";
    } else cur += s[i];
  }
  cells.push(cur.trim());
  return cells;
}

function startsBlock(line: string): boolean {
  return FENCE.test(line) || HEADING.test(line) || HR.test(line) || QUOTE.test(line) || LIST.test(line);
}

function parseBlocks(lines: string[], ids: Map<string, number>): Block[] {
  const out: Block[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (isBlank(line)) {
      i++;
      continue;
    }
    let m: RegExpExecArray | null;
    if ((m = FENCE.exec(line))) {
      const fence = m[1];
      const body: string[] = [];
      i++;
      while (i < lines.length && !new RegExp(`^ {0,3}${fence[0]}{${fence.length},}\\s*$`).test(lines[i])) body.push(lines[i++]);
      i++;
      out.push({ t: "code", lang: m[2] ?? "", v: body.join("\n") });
      continue;
    }
    if ((m = HEADING.exec(line))) {
      const c = parseInline(m[2] ?? "");
      const base = slugify(inlineText(c)) || "section";
      const n = ids.get(base) ?? 0;
      ids.set(base, n + 1);
      out.push({ t: "heading", level: m[1].length, c, id: n ? `${base}-${n}` : base });
      i++;
      continue;
    }
    if (HR.test(line)) {
      out.push({ t: "hr" });
      i++;
      continue;
    }
    if (QUOTE.test(line)) {
      const body: string[] = [];
      while (i < lines.length && !isBlank(lines[i]) && (QUOTE.test(lines[i]) || !startsBlock(lines[i]))) body.push(lines[i++].replace(QUOTE, ""));
      out.push({ t: "quote", c: parseBlocks(body, ids) });
      continue;
    }
    if ((m = LIST.exec(line))) {
      const ordered = /\d/.test(m[2]);
      const start = ordered ? parseInt(m[2], 10) : 1;
      const items: { task: boolean | null; c: Block[] }[] = [];
      while (i < lines.length) {
        const lm = LIST.exec(lines[i]);
        if (!lm || /\d/.test(lm[2]) !== ordered) break;
        const indent = lm[0].length;
        const body = [lines[i].slice(indent)];
        i++;
        // Continuation: indented lines (nested lists, wrapped text), and blank lines followed by indented ones.
        while (i < lines.length) {
          if (isBlank(lines[i])) {
            if (i + 1 < lines.length && /^\s{2,}\S/.test(lines[i + 1])) {
              body.push("");
              i++;
              continue;
            }
            break;
          }
          if (/^\s{2,}/.test(lines[i])) body.push(lines[i++].replace(new RegExp(`^ {0,${indent}}`), ""));
          else if (!startsBlock(lines[i])) body.push(lines[i++]);
          else break;
        }
        let task: boolean | null = null;
        const tm = /^\[([ xX])\]\s+/.exec(body[0]);
        if (tm) {
          task = tm[1] !== " ";
          body[0] = body[0].slice(tm[0].length);
        }
        items.push({ task, c: parseBlocks(body, ids) });
        while (i < lines.length && isBlank(lines[i]) && i + 1 < lines.length && LIST.test(lines[i + 1])) i++;
      }
      out.push({ t: "list", ordered, start, items });
      continue;
    }
    if (line.includes("|") && i + 1 < lines.length && TABLE_SEP.test(lines[i + 1]) && lines[i + 1].includes("-")) {
      const head = splitRow(line);
      const align = splitRow(lines[i + 1]).map((c) =>
        c.startsWith(":") && c.endsWith(":") ? "center" : c.endsWith(":") ? "right" : c.startsWith(":") ? "left" : null,
      );
      i += 2;
      const rows: Inline[][][] = [];
      while (i < lines.length && !isBlank(lines[i]) && lines[i].includes("|")) {
        const cells = splitRow(lines[i++]);
        rows.push(head.map((_, k) => parseInline(cells[k] ?? "")));
      }
      out.push({ t: "table", align, head: head.map(parseInline), rows });
      continue;
    }
    const para: string[] = [];
    while (i < lines.length && !isBlank(lines[i]) && !(para.length && startsBlock(lines[i]))) {
      if (para.length && lines[i].includes("|") && i + 1 < lines.length && TABLE_SEP.test(lines[i + 1])) break;
      para.push(lines[i++]);
    }
    if (para.length === 0) para.push(lines[i++]);
    out.push({ t: "p", c: parseInline(para.map((l) => l.trim()).join("\n")) });
  }
  return out;
}

/** Parses markdown into blocks. Raw HTML is never interpreted: it stays text. */
export function parseMarkdown(text: string): Block[] {
  return parseBlocks(stripFrontMatter(text).replace(/\r\n?/g, "\n").replace(/\t/g, "    ").split("\n"), new Map());
}

function closing(s: string, from: number, open: string, close: string): number {
  let depth = 0;
  for (let i = from; i < s.length; i++) {
    if (s[i] === "\\") i++;
    else if (s[i] === open) depth++;
    else if (s[i] === close && --depth === 0) return i;
  }
  return -1;
}

export function parseInline(s: string): Inline[] {
  const out: Inline[] = [];
  let text = "";
  const flush = () => {
    if (text) out.push({ t: "text", v: text });
    text = "";
  };
  let i = 0;
  while (i < s.length) {
    const ch = s[i];
    if (ch === "\\" && i + 1 < s.length && /[\\`*_{}[\]()#+\-.!|~<>]/.test(s[i + 1])) {
      text += s[i + 1];
      i += 2;
      continue;
    }
    if (ch === "\n") {
      if (text.endsWith("  ") || text.endsWith("\\")) {
        text = text.replace(/(\s{2,}|\\)$/, "");
        flush();
        out.push({ t: "br" });
      } else text += " ";
      i++;
      continue;
    }
    if (ch === "`") {
      const run = /^`+/.exec(s.slice(i))![0];
      const end = s.indexOf(run, i + run.length);
      if (end > 0) {
        flush();
        out.push({ t: "code", v: s.slice(i + run.length, end).replace(/^ (.*) $/, "$1") });
        i = end + run.length;
        continue;
      }
      text += run;
      i += run.length;
      continue;
    }
    if ((ch === "!" && s[i + 1] === "[") || ch === "[") {
      const img = ch === "!";
      const open = img ? i + 1 : i;
      const close = closing(s, open, "[", "]");
      if (close > 0 && s[close + 1] === "(") {
        const end = closing(s, close + 1, "(", ")");
        if (end > 0) {
          const label = s.slice(open + 1, close);
          const href = s.slice(close + 2, end).trim().replace(/\s+"[^"]*"$/, "").replace(/^<(.*)>$/, "$1");
          flush();
          out.push(img ? { t: "image", src: href, alt: label } : { t: "link", href, c: parseInline(label) });
          i = end + 1;
          continue;
        }
      }
    }
    if (ch === "<") {
      const m = /^<((?:https?:\/\/|mailto:)[^\s>]+)>/.exec(s.slice(i));
      if (m) {
        flush();
        out.push({ t: "link", href: m[1], c: [{ t: "text", v: m[1].replace(/^mailto:/, "") }] });
        i += m[0].length;
        continue;
      }
    }
    if (ch === "h" && /^https?:\/\//.test(s.slice(i)) && !/[\w/]$/.test(text)) {
      const m = /^https?:\/\/[^\s<]+[^\s<.,:;"')\]!?]/.exec(s.slice(i));
      if (m) {
        flush();
        out.push({ t: "link", href: m[0], c: [{ t: "text", v: m[0] }] });
        i += m[0].length;
        continue;
      }
    }
    if (ch === "~" && s[i + 1] === "~") {
      const end = s.indexOf("~~", i + 2);
      if (end > i + 2) {
        flush();
        out.push({ t: "del", c: parseInline(s.slice(i + 2, end)) });
        i = end + 2;
        continue;
      }
    }
    if (ch === "*" || ch === "_") {
      const double = s[i + 1] === ch;
      const marker = double ? ch + ch : ch;
      const inner = i + marker.length;
      // Intraword underscores (snake_case) are not emphasis.
      const intraword = ch === "_" && /\w/.test(s[i - 1] ?? "");
      if (!intraword && inner < s.length && !/\s/.test(s[inner])) {
        let end = inner;
        for (;;) {
          end = s.indexOf(marker, end + 1);
          if (end < 0) break;
          if (!/\s/.test(s[end - 1]) && (double || s[end + 1] !== ch) && !(ch === "_" && /\w/.test(s[end + marker.length] ?? ""))) break;
        }
        if (end > inner) {
          flush();
          out.push({ t: double ? "strong" : "em", c: parseInline(s.slice(inner, end)) });
          i = end + marker.length;
          continue;
        }
      }
    }
    text += ch;
    i++;
  }
  flush();
  return out;
}

/** Headings of a document, for the page outline. */
export function outline(blocks: Block[]): { level: number; text: string; id: string }[] {
  return blocks.flatMap((b) => (b.t === "heading" ? [{ level: b.level, text: inlineText(b.c), id: b.id }] : []));
}

export type ReaderCoreContext<Source = unknown> =
  | { kind: "none" }
  | { kind: "disabled"; workspace: { slug: string; name: string }; record: RepoRecord }
  | { kind: "empty"; workspace: { slug: string; name: string }; record: RepoRecord }
  | { kind: "error"; workspace: { slug: string; name: string }; record: RepoRecord }
  | {
      kind: "ok";
      workspace: { slug: string; name: string };
      record: RepoRecord;
      source: Source;
      branch: string;
      branches?: { name: string; facet_commit: string }[];
      sha: string;
      model: RepoModel;
      /** Name of the signed-in person in `.org/users.yaml`, or `null` if they aren't in it (no rights). */
      me: string | null;
      /** Roles and repository-admin state computed by the native gateway facet. */
      facetRoles?: Record<string, string>;
      isRepoAdmin?: boolean;
      hiddenParentDirs?: string[];
      tree: ReaderNode;
    };

/** Session-free reader core shared by the browser reader and the MCP connector. */
export async function resolveReaderCore<Source>(
  identity: { sub: string; emails: string[]; iss?: string },
  _slug: string,
  repoFullName: string,
  verified: { workspace: { slug: string; name: string }; record: RepoRecord },
  deps: {
    buildSource: (record: RepoRecord, branch?: string) => Promise<Source>;
    loadRepo: (source: Source) => Promise<{ sha: string; model: RepoModel; me?: string | null; tree?: ReaderNode; facetRoles?: Record<string, string>; isRepoAdmin?: boolean; hiddenParentDirs?: string[]; emptyRepo?: boolean }>;
    onError?: (err: unknown) => void;
  },
  branch?: string,
  branches?: { name: string; facet_commit: string }[],
): Promise<ReaderCoreContext<Source>> {
  if (!isValidRepo(repoFullName)) return { kind: "none" };
  const { workspace, record } = verified;
  if (!record.enabled) return { kind: "disabled", workspace, record };
  try {
    const selectedBranch = branch ?? record.defaultBranch;
    const source = await deps.buildSource(record, selectedBranch);
    const loaded = await deps.loadRepo(source);
    if (loaded.emptyRepo) return { kind: "empty", workspace, record };
    const { sha, model } = loaded;
    const me = loaded.me === undefined ? directoryName(model.org, identity.sub, identity.emails, identity.iss) : loaded.me;
    return { kind: "ok", workspace, record, source, branch: selectedBranch, branches, sha, model, me, facetRoles: loaded.facetRoles, isRepoAdmin: loaded.isRepoAdmin, hiddenParentDirs: loaded.hiddenParentDirs, tree: loaded.tree ?? visibleTree(model, me ?? "") };
  } catch (err) {
    deps.onError?.(err);
    return { kind: "error", workspace, record };
  }
}
