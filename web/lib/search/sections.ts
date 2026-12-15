// A text file cut into the units search ranks: markdown at its H1 to H3 headings, anything else as
// one section. Anchors come from the reader's own parser, so a link lands on the heading it renders.
import { isMarkdown, outline, parseMarkdown, stripFrontMatter } from "../reader.ts";

export type Section = {
  /** Document title: its first H1, otherwise the file name without extension. */
  title: string;
  /** Headings from the top of the document down to this section, H1 excluded. */
  headingPath: string[];
  /** Reader anchor of the section's heading; `null` for the top of the document. */
  anchor: string | null;
  body: string;
  /** 1-based line of the section's first line in the file. */
  startLine: number;
};

const fileTitle = (path: string) => (path.split("/").pop() ?? path).replace(/\.[^.]+$/, "") || path;

const HEADING = /^ {0,3}(#{1,6})\s+(.*?)(?:\s+#+)?\s*$/;
const FENCE = /^ {0,3}(`{3,}|~{3,})/;

export function sectionsOf(path: string, text: string): Section[] {
  const normalized = text.replace(/\r\n?/g, "\n");
  if (!isMarkdown(path)) return [{ title: fileTitle(path), headingPath: [], anchor: null, body: normalized, startLine: 1 }];

  const stripped = stripFrontMatter(normalized);
  const offset = normalized.slice(0, normalized.length - stripped.length).split("\n").length - 1;
  const lines = stripped.split("\n");

  // Heading lines, skipping fenced code, in document order.
  const headings: { line: number; level: number; text: string }[] = [];
  let fence: string | null = null;
  for (const [i, line] of lines.entries()) {
    const f = FENCE.exec(line);
    if (f) {
      if (!fence) fence = f[1][0];
      else if (f[1][0] === fence) fence = null;
      continue;
    }
    if (fence) continue;
    const h = HEADING.exec(line);
    if (h) headings.push({ line: i, level: h[1].length, text: h[2] });
  }

  // The reader's ids, matched by position; no anchor if the two parsers ever disagree.
  const ids = outline(parseMarkdown(stripped));
  const idOf = (k: number) => (ids.length === headings.length ? ids[k].id : null);
  const firstH1 = headings.find((h) => h.level === 1);
  const title = firstH1?.text.trim() || fileTitle(path);

  const sections: Section[] = [];
  const stack: { level: number; text: string }[] = [];
  let start = 0;
  let current: { headingPath: string[]; anchor: string | null } = { headingPath: [], anchor: null };
  const flush = (end: number) => {
    const body = lines.slice(start, end).join("\n");
    if (body.trim() || current.headingPath.length) sections.push({ title, ...current, body, startLine: start + 1 + offset });
  };
  for (const [k, h] of headings.entries()) {
    if (h.level > 3) continue;
    flush(h.line);
    while (stack.length && stack[stack.length - 1].level >= h.level) stack.pop();
    if (h.level > 1) stack.push({ level: h.level, text: h.text.trim() });
    start = h.line;
    // The first H1 is the page title in the reader: its section opens the page itself.
    current = { headingPath: stack.map((s) => s.text), anchor: h === firstH1 ? null : idOf(k) };
  }
  flush(lines.length);
  return sections.length ? sections : [{ title, headingPath: [], anchor: null, body: "", startLine: 1 }];
}
