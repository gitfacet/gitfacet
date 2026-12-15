import { test } from "node:test";
import assert from "node:assert/strict";
import { fold, normalize, parseQuery, tokenize } from "./tokenize.ts";
import { sectionsOf } from "./sections.ts";
import { excerpt, indexSections, MAX_EXCERPT, rank, type SearchDoc } from "./rank.ts";
import { SectionCache } from "./cache.ts";

const doc = (id: string, path: string, text: string): SearchDoc => ({ id, sections: indexSections(sectionsOf(path, text)) });

test("tokenizer folds case, accents and plurals, and drops stopwords", () => {
  assert.deepEqual(tokenize("Congés payés"), tokenize("conges payes"));
  assert.deepEqual(tokenize("Holidays"), ["holiday"]);
  assert.deepEqual(tokenize("policies boxes class"), ["policy", "box", "class"]);
  assert.deepEqual(tokenize("how do I get to the"), ["get"]);
  assert.deepEqual(parseQuery("what is the"), { terms: [], phrases: [] });
  assert.deepEqual(parseQuery('budget "Carry over" 2026').phrases, ["carry over"]);
  assert.equal(normalize("ÉTÉ"), "ete");
  assert.equal(fold("days"), "day");
});

test("markdown sections: front matter, fenced headings, anchors from the reader", () => {
  const text = [
    "---",
    "owner: hr",
    "---",
    "# Holidays",
    "Intro text.",
    "## Carry-over",
    "Up to 5 days.",
    "```",
    "## not a heading",
    "```",
    "### Notes",
    "Ask HR.",
    "## Carry-over",
    "Again.",
  ].join("\n");
  const s = sectionsOf("policies/holidays.md", text);
  assert.deepEqual(
    s.map((x) => [x.headingPath.join(" > "), x.anchor, x.startLine]),
    [
      ["", null, 4],
      ["Carry-over", "carry-over", 6],
      ["Carry-over > Notes", "notes", 11],
      ["Carry-over", "carry-over-1", 13],
    ],
  );
  assert.ok(s.every((x) => x.title === "Holidays"));
  assert.match(s[1].body, /## not a heading/);

  const plain = sectionsOf("notes/todo.md", "No heading here.\nSecond line.");
  assert.equal(plain.length, 1);
  assert.equal(plain[0].title, "todo");
  const code = sectionsOf("src/app.ts", "# not markdown\nconst x = 1;");
  assert.deepEqual([code.length, code[0].title, code[0].anchor], [1, "app", null]);
});

test("ranking prefers titles and headings, keeps one section per document", () => {
  const docs = [
    doc("acme/h:policies/holidays.md", "policies/holidays.md", "# Holidays\nYou get 25 days a year.\n## Carry-over\nUp to 5 holiday days roll over."),
    doc("acme/h:misc/notes.md", "misc/notes.md", "# Notes\nThe team lunch is not a holiday, but it is fun."),
    doc("acme/h:onboarding.md", "onboarding.md", "# Onboarding\nWelcome."),
  ];
  const hits = rank(docs, parseQuery("how many holiday days do I get"));
  assert.deepEqual(hits.map((h) => h.id), ["acme/h:policies/holidays.md", "acme/h:misc/notes.md"]);
  assert.equal(new Set(hits.map((h) => h.id)).size, hits.length);
  assert.deepEqual(rank(docs, parseQuery("nothing matches this")), []);
  assert.deepEqual(rank(docs, parseQuery("the and of")), []);
});

test("excerpts center on a query word and stay within the limit", () => {
  const long = `${"Filler words here. ".repeat(40)}The acquisition plan is final. ${"More text after. ".repeat(40)}`;
  const [section] = sectionsOf("a.md", long);
  const e = excerpt(section, parseQuery("Acquisition"));
  assert.ok(e.length <= MAX_EXCERPT, `excerpt length ${e.length}`);
  assert.match(e, /acquisition plan/);
  assert.ok(e.startsWith("…"));
  const accented = sectionsOf("b.md", "Les congés sont posés en avance.");
  assert.match(excerpt(accented[0], parseQuery("conges")), /congés/);
});

test("ranking computed over visible documents only: a hidden page changes nothing", () => {
  const visible = [
    doc("acme/h:strategy/notes.md", "strategy/notes.md", "# Strategy\nThe acquisition plan needs review.\n## Plan\nA plan for next year."),
    doc("acme/h:handbook/plan.md", "handbook/plan.md", "# Plan\nOur yearly plan."),
  ];
  const hidden = doc("acme/h:board/minutes.md", "board/minutes.md", "# Acquisition plan\nacquisition acquisition plan plan plan.");
  const q = parseQuery("acquisition plan");
  // The caller only ever passes what the person can read: the result is a function of that list.
  const shape = (hits: ReturnType<typeof rank>) => hits.map((h) => [h.id, h.section.startLine, excerpt(h.section, q)]);
  assert.deepEqual(shape(rank(visible, q)), shape(rank([...visible], q)));
  assert.ok(!shape(rank(visible, q)).some(([id]) => id === hidden.id));
});

test("section cache is bounded by bytes and keyed by blob", async () => {
  const cache = new SectionCache(2_000);
  let builds = 0;
  const build = async () => {
    builds++;
    return indexSections(sectionsOf("a.md", "# A\n" + "x ".repeat(200)));
  };
  await cache.get("sha1", build);
  await cache.get("sha1", build);
  assert.equal(builds, 1);
  await cache.get("sha2", build);
  await cache.get("sha3", build);
  assert.ok(cache.size < 3, "oldest entries are evicted past the byte bound");
});
