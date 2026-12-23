import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { canEditFile, editableText, hasConflictMarkers } from "./file-edit.ts";
import { parseFileSave, previewFileSave, saveFile, type FileSaveDeps } from "./file-save.ts";
import { gatewayCommit } from "./gateway-commit.ts";
import { lineDiff } from "./line-diff.ts";
import { GatewayWriteError } from "./server/repo-write-git.ts";
import type { RepoRecord } from "./store.ts";

const BASE = "one\ntwo\nthree\nfour\nfive\n";
const record = { id: "r", workspaceId: "w", storageProvider: "managed_github", repoSlug: "workspace", githubRepo: "o/r", defaultBranch: "main", enabled: true } as RepoRecord;

/** A real Git remote standing in for the gateway, and the save wired to it like the route does. */
function setup(t: TestContext, files: Record<string, string> = { "doc.md": BASE, "other.md": "other\n" }, role = "write") {
  const root = mkdtempSync(join(tmpdir(), "file-save-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const bare = join(root, "acme", "workspace.git");
  const work = join(root, "colleague");
  const env = { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_AUTHOR_NAME: "bob", GIT_AUTHOR_EMAIL: "bob@acme.test", GIT_COMMITTER_NAME: "bob", GIT_COMMITTER_EMAIL: "bob@acme.test" };
  const git = (dir: string, ...args: string[]) => execFileSync("git", ["-C", dir, ...args], { env, stdio: ["ignore", "pipe", "ignore"] });
  mkdirSync(bare, { recursive: true });
  git(bare, "init", "-q", "--bare", "-b", "main");
  git(root, "clone", "-q", bare, work);
  /** A colleague pushes from their own clone. */
  const push = (changes: Record<string, string | null>) => {
    for (const [path, text] of Object.entries(changes)) {
      if (text === null) rmSync(join(work, path));
      else writeFileSync(join(work, path), text);
    }
    git(work, "add", "-A");
    git(work, "commit", "-qm", "colleague");
    git(work, "push", "-q", "origin", "HEAD:main");
  };
  git(work, "checkout", "-q", "-b", "main");
  push(files);

  const head = () => git(bare, "rev-parse", "main").toString().trim();
  const show = (path: string) => git(bare, "show", `main:${path}`).toString();
  const hooks: { beforeCommit?: () => void; beforePush?: () => void } = {};
  const deps = (path: string): FileSaveDeps => ({
    load: async () => {
      let bytes: Buffer;
      try {
        bytes = git(bare, "cat-file", "blob", `main:${path}`);
      } catch {
        return null;
      }
      return { me: "alice", role, blobSha: git(bare, "rev-parse", `main:${path}`).toString().trim(), bytes };
    },
    headSha: async () => head(),
    commit: (parent, change) => {
      hooks.beforeCommit?.();
      let reads = 0;
      return gatewayCommit({
        gateway: `file://${root}`, workspaceSlug: "acme", repo: record, branch: "main", parent, token: "t", changes: change.files, message: change.message, author: change.author,
        upstreamHead: async () => {
          const sha = head();
          // The second read is the last check before the push: what happens after it races with the push.
          if (++reads === 2) hooks.beforePush?.();
          return sha;
        },
      });
    },
    statusOf: (err) => (err instanceof GatewayWriteError ? err.status : null),
  });
  const reviewAndSave = async (req: { path: string; baseText: string; text: string }, between?: () => void) => {
    const change = { ...req, message: "Edit" };
    const seen = await previewFileSave(deps(req.path), change);
    assert.ok(seen.ok, JSON.stringify(seen));
    between?.();
    return saveFile(deps(req.path), { ...change, digest: seen.preview.digest, email: "alice@acme.test" });
  };
  return { root, bare, work, git, push, head, show, hooks, deps, reviewAndSave };
}

test("saving makes one commit on main, by the person, with that file only", async (t) => {
  const r = setup(t);
  const before = r.head();
  const out = await r.reviewAndSave({ path: "doc.md", baseText: BASE, text: BASE.replace("two", "TWO") });
  assert.deepEqual(out, { ok: true, commitSha: r.head() });
  assert.equal(r.git(r.bare, "log", "-1", "--format=%P %an %ae %s", "main").toString().trim(), `${before} alice alice@acme.test Edit`);
  assert.equal(r.git(r.bare, "diff", "--name-only", before, "main").toString().trim(), "doc.md");
  assert.equal(r.show("doc.md"), BASE.replace("two", "TWO"));
});

test("a push to other files, before or during the save, is kept and doesn't interrupt it", async (t) => {
  const r = setup(t);
  let n = 0;
  const other = () => r.push({ "other.md": `colleague ${++n}\n` });
  r.hooks.beforeCommit = () => n < 2 && other();
  const out = await r.reviewAndSave({ path: "doc.md", baseText: BASE, text: BASE + "six\n" }, other);
  assert.ok(out.ok);
  assert.equal(n, 2);
  assert.equal(r.show("doc.md"), BASE + "six\n");
  assert.equal(r.show("other.md"), "colleague 2\n");
});

test("a push landing between the last check and our push is not overwritten", async (t) => {
  const r = setup(t);
  let raced = false;
  r.hooks.beforePush = () => {
    if (!raced) r.push({ "other.md": "raced\n" });
    raced = true;
  };
  assert.ok((await r.reviewAndSave({ path: "doc.md", baseText: BASE, text: BASE + "six\n" })).ok);
  assert.equal(r.show("other.md"), "raced\n");
  assert.equal(r.show("doc.md"), BASE + "six\n");
});

test("a branch that never stops moving ends with nothing written", async (t) => {
  const r = setup(t);
  let n = 0;
  r.hooks.beforeCommit = () => r.push({ "other.md": `${++n}\n` });
  const out = await r.reviewAndSave({ path: "doc.md", baseText: BASE, text: BASE + "six\n" });
  assert.equal(!out.ok && out.error, "moved");
  assert.equal(r.show("doc.md"), BASE);
});

test("changes to other lines of the same file are combined, after a new review", async (t) => {
  const r = setup(t);
  const theirs = BASE.replace("one", "ONE");
  const mine = BASE.replace("five", "FIVE");
  // They push after the review: what would be written is no longer what was reviewed.
  const stale = await r.reviewAndSave({ path: "doc.md", baseText: BASE, text: mine }, () => r.push({ "doc.md": theirs }));
  assert.equal(!stale.ok && stale.error, "changed");
  assert.equal(r.show("doc.md"), theirs);

  const again = await previewFileSave(r.deps("doc.md"), { path: "doc.md", baseText: BASE, text: mine, message: "Edit" });
  assert.ok(again.ok && again.preview.merged);
  assert.deepEqual(again.preview.files[0].lines.filter((l) => l.kind === "add" || l.kind === "del").map((l) => l.text), ["five", "FIVE"]);
  assert.ok((await r.reviewAndSave({ path: "doc.md", baseText: BASE, text: mine })).ok);
  assert.equal(r.show("doc.md"), "ONE\ntwo\nthree\nfour\nFIVE\n");
});

test("changes to the same lines write nothing and return both versions; the resolved text can be saved", async (t) => {
  const r = setup(t);
  const theirs = BASE.replace("three", "theirs");
  const mine = BASE.replace("three", "mine");
  const out = await r.reviewAndSave({ path: "doc.md", baseText: BASE, text: mine }, () => r.push({ "doc.md": theirs }));
  assert.ok(!out.ok);
  assert.deepEqual([out.status, out.error, out.current], [409, "conflict", theirs]);
  assert.equal(out.merged, "one\ntwo\n<<<<<<< Your version\nmine\n=======\ntheirs\n>>>>>>> Latest version\nfour\nfive\n");
  assert.ok(hasConflictMarkers(out.merged!));
  assert.equal(r.show("doc.md"), theirs);

  const resolved = BASE.replace("three", "both");
  assert.ok(!hasConflictMarkers(resolved));
  assert.ok((await r.reviewAndSave({ path: "doc.md", baseText: out.current!, text: resolved })).ok);
  assert.equal(r.show("doc.md"), resolved);
});

test("a file deleted meanwhile is not created again", async (t) => {
  const r = setup(t);
  const out = await r.reviewAndSave({ path: "doc.md", baseText: BASE, text: "x\n" }, () => r.push({ "doc.md": null }));
  assert.deepEqual([!out.ok && out.status, !out.ok && out.error], [404, "not_found"]);
  assert.throws(() => r.show("doc.md"));
});

test("saving again a text that is already there says so", async (t) => {
  const r = setup(t);
  const req = { path: "doc.md", baseText: BASE, text: "x\n", message: "Edit" };
  assert.ok((await r.reviewAndSave(req)).ok);
  const out = await previewFileSave(r.deps("doc.md"), req);
  assert.equal(!out.ok && out.error, "already_saved");
});

test("someone who can only read gets no diff and no commit", async (t) => {
  const r = setup(t, undefined, "read");
  const req = { path: "doc.md", baseText: "guess\n", text: "x\n", message: "Edit" };
  for (const out of [await previewFileSave(r.deps("doc.md"), req), await saveFile(r.deps("doc.md"), { ...req, digest: "0".repeat(64) })]) {
    assert.deepEqual(out, { ok: false, status: 403, error: "forbidden", message: "You can read this file, but not change it." });
  }
});

test("bytes are kept: CRLF, and no conversion by .gitattributes of this file or others", async (t) => {
  const r = setup(t, { "doc.md": "a\r\nb\r\n", "crlf.txt": "x\r\ny\r\n" });
  r.push({ ".gitattributes": "* text=auto eol=lf\n" });
  const before = r.head();
  assert.ok((await r.reviewAndSave({ path: "doc.md", baseText: "a\nb\n", text: "a\nB\n" })).ok);
  assert.equal(r.show("doc.md"), "a\r\nB\r\n");
  assert.equal(r.git(r.bare, "diff", "--name-only", before, "main").toString().trim(), "doc.md");
});

test("a symbolic link is never written through", async (t) => {
  const r = setup(t);
  const outside = join(r.root, "outside.txt");
  writeFileSync(outside, "safe\n");
  symlinkSync(outside, join(r.work, "link.md"));
  r.push({});
  const out = await r.reviewAndSave({ path: "link.md", baseText: outside, text: "pwned\n" });
  assert.equal(!out.ok && out.error, "no_write");
  assert.equal(readFileSync(outside, "utf8"), "safe\n");
});

test("who can edit which file", () => {
  assert.ok(canEditFile("write", "docs/a.md") && canEditFile("admin", "a.md"));
  for (const role of ["read", "none", undefined]) assert.equal(canEditFile(role, "a.md"), false);
  for (const path of [".permissions", "docs/.permissions", ".org/identities.yaml", ".org/groups/a.yaml"]) assert.equal(canEditFile("admin", path), false);
});

test("files a text box would damage can't be edited", () => {
  const b = (s: string) => Buffer.from(s);
  assert.deepEqual(editableText(b("﻿a\r\nb")), { ok: true, text: "﻿a\nb", crlf: true });
  for (const bytes of [null, b("a\0"), Buffer.from([0xff, 0xfe]), b("a\r\nb\n"), b("\na\r\n"), b("a\rb"), Buffer.alloc(512 * 1024 + 1, "a"), b("version https://git-lfs.github.com/spec/v1\n")])
    assert.equal(editableText(bytes).ok, false);
});

test("request parsing", () => {
  const ok = { path: "a/b.md", baseText: "a\r\n", text: "b" };
  assert.deepEqual(parseFileSave(ok), { path: "a/b.md", baseText: "a\n", text: "b", message: "Update a/b.md" });
  for (const bad of [null, {}, { ...ok, path: "" }, { ...ok, path: "../x" }, { ...ok, path: "a//b" }, { ...ok, text: 1 }, { ...ok, message: 1 }, { ...ok, message: "x".repeat(2001) }]) assert.equal(parseFileSave(bad), null);
});

test("the diff of a large rewrite stays bounded", () => {
  const lines = (p: string) => Array.from({ length: 50_000 }, (_, i) => p + i).join("\n");
  const diff = lineDiff(`top\n${lines("a")}`, `top\n${lines("b")}`);
  assert.equal(diff.length, 100_001);
});
