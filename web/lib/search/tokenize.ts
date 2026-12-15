// Words for ranking: lowercase, accents removed ("Congés" and "conges" match), split on anything
// that isn't a letter or digit, common English and French words dropped, plurals folded.

const STOPWORDS = new Set(
  [
    // English
    "a an and are as at be been but by can could did do does for from had has have how i if in into is it its me my no not of on or our so than that the their them then there these they this to too was we were what when where which who why will with would you your",
    // French (accents already removed)
    "a au aux avec ce ces cette comme dans de des du elle en est et etre il ils je la le les leur lui ma mais me mes mon ne nos notre nous on ou par pas pour qu que qui sa se ses son sur ta te tes ton tu un une vos votre vous y",
  ]
    .join(" ")
    .split(" "),
);

const MAX_TOKEN = 40;

/** Lowercase, without diacritics. */
export function normalize(text: string): string {
  return text.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();
}

/** Light plural folding, the same for documents and queries: "holidays" → "holiday", "boxes" → "box". */
export function fold(word: string): string {
  if (word.length > 4 && word.endsWith("ies")) return `${word.slice(0, -3)}y`;
  if (word.length > 4 && /(?:ss|x|z|ch|sh)es$/.test(word)) return word.slice(0, -2);
  if (word.length > 3 && /[sx]$/.test(word) && !word.endsWith("ss") && !/\d$/.test(word.slice(0, -1))) return word.slice(0, -1);
  return word;
}

/** Ranking terms of a text, in order (duplicates kept). */
export function tokenize(text: string): string[] {
  const out: string[] = [];
  for (const raw of normalize(text).split(/[^\p{L}\p{N}]+/u)) {
    if (!raw || raw.length > MAX_TOKEN || STOPWORDS.has(raw)) continue;
    out.push(fold(raw));
  }
  return out;
}

export type ParsedQuery = { terms: string[]; phrases: string[] };

/** Distinct query terms, plus quoted phrases (normalized, for an exact-match bonus). */
export function parseQuery(query: string): ParsedQuery {
  const phrases = [...query.matchAll(/"([^"]+)"/g)].map((m) => normalize(m[1]).replace(/\s+/g, " ").trim()).filter(Boolean);
  return { terms: [...new Set(tokenize(query))], phrases };
}
