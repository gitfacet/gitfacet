import { test } from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import { MAX_PDF_BYTES, pdfDisplay, pdfResponse, pdfUrl } from "./reader-pdf.ts";
import { visibleTree } from "./reader.ts";
import type { RepoRecord } from "./store.ts";
import { contextAs, type OkContext } from "./view-as.ts";

const FILES: Record<string, string> = {
  ".org/users.yaml": "version: 2\nusers:\n  root:\n    sub: user_r\n",
  ".permissions": "version: 2\ngrants:\n  alice: read\n  bob: read\n  root: admin\n",
  "guide.pdf": "%PDF-guide",
  "huge.pdf": "%PDF-huge",
  "notes.md": "# Notes",
  "docs/Été 100% (v2).PDF": "%PDF-summer",
  "hr/.permissions": "version: 2\ninherit: false\ngrants:\n  bob: read\n",
  "hr/salaries.pdf": "%PDF-secret",
};
const model = await buildModel(
  [
    ...["docs", "hr", ".org"].map((path) => ({ path, type: "dir" as const })),
    ...Object.keys(FILES).map((path) => ({ path, type: "file" as const, size: path === "huge.pdf" ? MAX_PDF_BYTES + 1 : 5000 })),
  ],
  async (p) => FILES[p],
);
const as = (me: string | null): OkContext<string> => ({
  kind: "ok", workspace: { slug: "acme", name: "Acme" }, record: {} as RepoRecord, source: "src", branch: "main", sha: "a".repeat(40), model, me, tree: visibleTree(model, me ?? ""),
});
function reader() {
  const opened: string[] = [];
  const read = async (_s: string, _sha: string, path: string) => {
    opened.push(path);
    return new Uint8Array(Buffer.from(FILES[path]));
  };
  return { opened, read };
}

test("a member without rights gets nothing, and nothing is read", async () => {
  const { opened, read } = reader();
  const missing = await pdfResponse(as("alice"), "hr/missing.pdf", read);
  const missingText = await missing.text();
  // Hidden folder, hidden from a repository admin too, not in the directory at all.
  for (const [who, path] of [["alice", "hr/salaries.pdf"], ["root", "hr/salaries.pdf"], [null, "guide.pdf"], [null, "hr/salaries.pdf"], ["alice", "docs/../hr/salaries.pdf"], ["alice", ""]] as const) {
    const res = await pdfResponse(as(who), path, read);
    assert.equal(res.status, 404, `${who} ${path}`);
    assert.equal(await res.text(), missingText, "same answer as a missing file");
    assert.deepEqual([...res.headers], [...missing.headers]);
  }
  assert.deepEqual(opened, []);
});

test("the gateway's own answer for the caller wins over the rules in the model", async () => {
  const { opened, read } = reader();
  assert.equal((await pdfResponse({ ...as("alice"), facetRoles: { "guide.pdf": "none" } }, "guide.pdf", read)).status, 404);
  assert.deepEqual(opened, []);
});

test("viewing as someone else only narrows what is served", async () => {
  const { opened, read } = reader();
  const bob = as("bob");
  assert.equal((await pdfResponse(contextAs(bob, bob, "alice"), "hr/salaries.pdf", read)).status, 404, "alice can't read it");
  const alice = as("alice");
  assert.equal((await pdfResponse(contextAs(alice, alice, "bob"), "hr/salaries.pdf", read)).status, 404, "the caller can't read it");
  assert.deepEqual(opened, []);
});

test("someone with rights gets the PDF, typed as a PDF", async () => {
  const { opened, read } = reader();
  const res = await pdfResponse(as("bob"), "hr/salaries.pdf", read);
  assert.equal(res.status, 200);
  assert.equal(res.headers.get("content-type"), "application/pdf");
  assert.equal(res.headers.get("x-content-type-options"), "nosniff");
  assert.equal(await res.text(), "%PDF-secret");
  assert.deepEqual(opened, ["hr/salaries.pdf"]);
  const accents = await pdfResponse(as("alice"), "docs/Été 100% (v2).PDF", read);
  assert.equal(accents.headers.get("content-disposition"), "inline; filename=\"_t_ 100_ (v2).PDF\"; filename*=UTF-8''%C3%89t%C3%A9%20100%25%20%28v2%29.PDF");
});

test("only PDFs of a size the gateway sends are served, and a failure reveals nothing", async () => {
  const { opened, read } = reader();
  for (const p of ["notes.md", "docs", ".permissions"]) assert.equal((await pdfResponse(as("alice"), p, read)).status, 404, p);
  assert.equal((await pdfResponse(as("alice"), "huge.pdf", read)).status, 413);
  assert.deepEqual(opened, []);
  const res = await pdfResponse(as("alice"), "guide.pdf", async () => Promise.reject(new Error("boom with details")));
  assert.equal(res.status, 503);
  assert.doesNotMatch(await res.text(), /boom/);
});

test("what the reader page does with a file", () => {
  assert.equal(pdfDisplay("a.PDF", 5000), "pdf");
  assert.equal(pdfDisplay("a.pdf", MAX_PDF_BYTES + 1), "too-large");
  assert.equal(pdfDisplay("a.pdf", 130), null, "a Git LFS pointer is read as text");
  assert.equal(pdfDisplay("a.md", 5000), null);
  const url = new URL(pdfUrl("id-1", "docs/a&b #1.pdf", "feat/x"), "http://x");
  assert.equal(url.pathname, "/api/org/repos/id-1/pdf");
  assert.deepEqual([...url.searchParams], [["path", "docs/a&b #1.pdf"], ["branch", "feat/x"]]);
});
