import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { backUpMain } from "./github-backup.ts";
import { gitMirrorEnv } from "./storage-migration.ts";

const job = {
  id: "repo", lease: "lease",
  source: { fullName: "shard/r-0123456789abcdefghjkmnpqrs", id: 5, installationId: 10 },
  target: { fullName: "team/original", ownerId: 22, id: 6, installationId: 11 },
};

function setup(overrides: object = {}) {
  const calls: string[] = [];
  let previous = "b".repeat(40);
  let current = "a".repeat(40);
  const deps: Parameters<typeof backUpMain>[1] = {
    sourceToken: async () => "source-read",
    targetToken: async () => "backup-write",
    authorized: async () => true,
    apiUrl: "https://api.example.test",
    webUrl: "https://example.test",
    fetch: async (url, opts) => {
      const source = String(url).includes("/repositories/5");
      const repo = source ? job.source : job.target;
      assert.equal(new Headers(opts?.headers).get("authorization"), source ? "Bearer source-read" : "Bearer backup-write");
      assert.equal(opts?.redirect, "error");
      if (String(url).endsWith("/git/ref/heads/main"))
        return Response.json({ ref: "refs/heads/main", object: { type: "commit", sha: source ? current : previous } });
      return Response.json({
        id: repo.id, full_name: repo.fullName, private: true, visibility: "private", default_branch: "main",
        owner: { id: 22 }, ...(source ? {} : overrides),
      });
    },
    git: async (args) => { calls.push(args[0]); },
  };
  return { calls, deps, heads: (s: string, t: string) => { current = s; previous = t; } };
}

test("no write for identical heads or a changed, transferred, archived or public destination", async () => {
  const same = setup();
  same.heads("a".repeat(40), "a".repeat(40));
  assert.deepEqual(await backUpMain(job, same.deps), { sha: "a".repeat(40) });
  same.deps.authorized = async () => false;
  assert.deepEqual(await backUpMain(job, same.deps), { error: "identity" });
  assert.deepEqual(same.calls, []);
  for (const change of [{ private: false }, { visibility: "public" }, { id: 7 }, { owner: { id: 77 } },
                        { full_name: "other/original" }, { archived: true }, { default_branch: "trunk" }]) {
    const { deps, calls } = setup(change);
    assert.deepEqual(await backUpMain(job, deps), { error: "identity" });
    assert.deepEqual(calls, []);
  }
});

test("authorization lost during fetch, a moving target, and provider errors fail closed", async () => {
  const s = setup();
  s.deps.authorized = async () => false;
  assert.deepEqual(await backUpMain(job, s.deps), { error: "identity" });
  assert.ok(!s.calls.includes("push"));
  s.deps.git = async ([cmd]) => { if (cmd === "fetch") s.heads("a".repeat(40), "c".repeat(40)); };
  assert.deepEqual(await backUpMain(job, s.deps), { error: "diverged" });
  s.deps.targetToken = async () => { throw new Error("provider secret"); };
  assert.deepEqual(await backUpMain(job, s.deps), { error: "unavailable" });
});

test("real Git copies complete main history, including restricted files, and never imports or overwrites a divergent backup", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "gf-backup-test-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const src = join(dir, "source");
  const dst = join(dir, "backup.git");
  const run = (cwd: string, ...args: string[]) => execFileSync("git", args, {
    cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"],
    env: { ...gitMirrorEnv("fixture"), GIT_ALLOW_PROTOCOL: "file" },
  }).trim();
  run(dir, "init", "-q", "-b", "main", src);
  run(src, "config", "user.name", "Test");
  run(src, "config", "user.email", "test@example.test");
  await writeFile(join(src, ".permissions"), "private");
  run(src, "add", ".");
  run(src, "commit", "-qm", "root");
  run(dir, "clone", "-q", "--bare", src, dst);
  const base = run(src, "rev-parse", "HEAD");
  await mkdir(join(src, ".org"));
  await writeFile(join(src, ".org/identities.yaml"), "sensitive");
  await writeFile(join(src, "hidden.txt"), "restricted");
  run(src, "add", ".");
  run(src, "commit", "-qm", "private update");
  const head = run(src, "rev-parse", "HEAD");
  const s = setup();
  s.heads(head, base);
  s.deps.git = async (args, cwd, token) => {
    s.calls.push(args[0]);
    assert.ok(!args.join(" ").includes("backup-write"));
    if (args[0] === "fetch") assert.equal(token, "source-read");
    if (args[0] === "push") assert.equal(token, "backup-write");
    run(cwd, ...args.map(arg => arg === `https://example.test/${job.source.fullName}.git` ? src :
      arg === `https://example.test/${job.target.fullName}.git` ? dst : arg));
    if (args[0] === "push") s.heads(head, run(dst, "rev-parse", "main"));
  };
  assert.deepEqual(await backUpMain(job, s.deps), { sha: head });
  assert.equal(run(dst, "show", "main:hidden.txt"), "restricted");
  assert.equal(run(dst, "show", "main:.org/identities.yaml"), "sensitive");
  assert.equal(run(dst, "show", "main^:.permissions"), "private");
  run(src, "checkout", "-qb", "external", base);
  run(src, "commit", "--allow-empty", "-qm", "external only");
  const different = run(src, "rev-parse", "HEAD");
  run(src, "push", "-q", "--force", dst, "external:main");
  s.heads(head, different);
  assert.deepEqual(await backUpMain(job, s.deps), { error: "diverged" });
  assert.equal(s.calls.filter((c) => c === "push").length, 1);
  assert.equal(run(dst, "rev-parse", "main"), different);
  assert.equal(run(src, "rev-parse", "main"), head);
});
