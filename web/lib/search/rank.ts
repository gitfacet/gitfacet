// BM25F over sections. The caller passes only documents the person can read: every statistic
// (document frequencies, average lengths) is computed from that list, so content they can't read
// never changes a score, an order or an excerpt.
import type { Section } from "./sections.ts";
import { normalize, tokenize, type ParsedQuery } from "./tokenize.ts";

const FIELDS = ["title", "heading", "body"] as const;
type Field = (typeof FIELDS)[number];
const WEIGHT: Record<Field, number> = { title: 3, heading: 2, body: 1 };
const K1 = 1.2;
const B = 0.75;
const PHRASE_BONUS = 2;
export const MAX_RESULTS = 10;
export const MAX_EXCERPT = 300;

export type IndexedSection = Section & {
  tf: Record<Field, Map<string, number>>;
  len: Record<Field, number>;
  /** Title, headings and body, normalized with single spaces: for phrase matches. */
  flat: string;
};

const counts = (terms: string[]) => {
  const m = new Map<string, number>();
  for (const t of terms) m.set(t, (m.get(t) ?? 0) + 1);
  return m;
};

/** Tokenizes a file's sections once; the result depends only on the file's text. */
export function indexSections(sections: Section[]): IndexedSection[] {
  return sections.map((s) => {
    const text: Record<Field, string> = { title: s.title, heading: s.headingPath.join(" "), body: s.body };
    const terms = { title: tokenize(text.title), heading: tokenize(text.heading), body: tokenize(text.body) };
    return {
      ...s,
      tf: { title: counts(terms.title), heading: counts(terms.heading), body: counts(terms.body) },
      len: { title: terms.title.length, heading: terms.heading.length, body: terms.body.length },
      flat: normalize(`${text.title} ${text.heading} ${text.body}`).replace(/\s+/g, " "),
    };
  });
}

/** Rough memory size of indexed sections, for the cache bound. */
export const indexedBytes = (sections: IndexedSection[]) => sections.reduce((n, s) => n + s.body.length * 2 + s.flat.length * 2 + 64, 0);

export type SearchDoc = { id: string; sections: IndexedSection[] };
export type Hit = { id: string; section: IndexedSection; score: number };

/** The best section of each of the top documents, by relevance; ties by id then position. */
export function rank(docs: SearchDoc[], query: ParsedQuery, limit = MAX_RESULTS): Hit[] {
  if (query.terms.length === 0 && query.phrases.length === 0) return [];
  const all = docs.flatMap((d) => d.sections.map((section) => ({ id: d.id, section })));
  const n = all.length;
  if (n === 0) return [];
  const avg = Object.fromEntries(FIELDS.map((f) => [f, all.reduce((sum, x) => sum + x.section.len[f], 0) / n || 1])) as Record<Field, number>;
  const df = new Map<string, number>();
  for (const t of query.terms) df.set(t, all.filter((x) => FIELDS.some((f) => x.section.tf[f].has(t))).length);

  const best = new Map<string, Hit>();
  for (const { id, section } of all) {
    let score = 0;
    for (const t of query.terms) {
      let tf = 0;
      for (const f of FIELDS) {
        const raw = section.tf[f].get(t) ?? 0;
        if (raw) tf += (WEIGHT[f] * raw) / (1 - B + (B * section.len[f]) / avg[f]);
      }
      if (!tf) continue;
      const d = df.get(t)!;
      score += Math.log(1 + (n - d + 0.5) / (d + 0.5)) * (tf / (K1 + tf));
    }
    for (const p of query.phrases) if (section.flat.includes(p)) score += PHRASE_BONUS;
    if (score <= 0) continue;
    const prev = best.get(id);
    if (!prev || score > prev.score || (score === prev.score && section.startLine < prev.section.startLine)) best.set(id, { id, section, score });
  }
  return [...best.values()]
    .sort((a, b) => b.score - a.score || a.id.localeCompare(b.id) || a.section.startLine - b.section.startLine)
    .slice(0, limit);
}

/** At most `MAX_EXCERPT` characters of the section's body, around the first query word it contains. */
export function excerpt(section: Section, query: ParsedQuery): string {
  const body = section.body.replace(/\s+/g, " ").trim();
  if (!body) return "";
  // Map each normalized position back to the original text (accents removed shift positions).
  const map: number[] = [];
  let norm = "";
  for (let i = 0; i < body.length; i++) {
    const c = normalize(body[i]);
    for (let k = 0; k < c.length; k++) map.push(i);
    norm += c;
  }
  let at = -1;
  for (const t of [...query.phrases, ...query.terms]) {
    const m = new RegExp(`(?:^|[^\\p{L}\\p{N}])${t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`, "u").exec(norm);
    if (m) {
      const pos = map[m.index + (m[0].length - t.length)];
      if (at === -1 || pos < at) at = pos;
    }
  }
  const start = at <= 80 ? 0 : body.lastIndexOf(" ", at - 80) + 1;
  const head = start > 0 ? "…" : "";
  const room = MAX_EXCERPT - head.length;
  if (body.length - start <= room) return head + body.slice(start);
  let cut = body.lastIndexOf(" ", start + room - 1);
  if (cut <= start) cut = start + room - 1;
  return `${head}${body.slice(start, cut)}…`;
}
