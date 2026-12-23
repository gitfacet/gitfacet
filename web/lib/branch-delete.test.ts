import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { deleteBranch } from "./branch-delete.ts";

const cloneUrl = "https://gateway.test/acme/handbook.git";

test("deleteBranch deletes a real branch only while it is at the expected tip", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "gfct-branch-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.test", ...args], { cwd: dir, encoding: "utf8" }).trim();
  git("init", "-q", "--bare", "-b", "main");
  const tree = execFileSync("git", ["mktree"], { cwd: dir, input: "", encoding: "utf8" }).trim();
  const first = git("commit-tree", tree, "-m", "first");
  const second = git("commit-tree", tree, "-p", first, "-m", "second");
  git("update-ref", "refs/heads/main", first);
  git("update-ref", "refs/heads/feat/guide", second);
  const requests: Request[] = [];
  const serve = (async (url: string, init: RequestInit) => {
    requests.push(new Request(url, init));
    const out = execFileSync("git", ["receive-pack", "--stateless-rpc", "."], { cwd: dir, input: init.body as string });
    return new Response(new Uint8Array(out));
  }) as typeof fetch;
  const remove = (tip: string) => deleteBranch({ cloneUrl, token: "secret", branch: "feat/guide", tip }, serve);

  assert.equal(await remove(first), false);
  assert.equal(git("rev-parse", "refs/heads/feat/guide"), second);
  assert.equal(await remove(second), true);
  assert.deepEqual(git("for-each-ref", "--format=%(refname)").split("\n"), ["refs/heads/main"]);
  assert.equal(requests[0].url, cloneUrl + "/git-receive-pack");
  assert.equal(requests[0].redirect, "error");
  assert.equal(requests[0].headers.get("authorization"), "Basic " + Buffer.from("gitfacet-web:secret").toString("base64"));
});

test("deleteBranch reports false for a refusal, an unreadable answer or an unsafe name", async () => {
  const tip = "1".repeat(40);
  const answer = (body: string, status = 200) => (async () => new Response(body, { status })) as typeof fetch;
  const run = (fetchImpl: typeof fetch, fields = {}) => deleteBranch({ cloneUrl, token: "t", branch: "topic", tip, ...fields }, fetchImpl);
  assert.equal(await run(answer("000eunpack ok\n0018ok refs/heads/topic\n0000")), true);
  for (const body of ["", "zzzz", "0003", "ffffunpack ok\n", "000eunpack ok\n0000", "000eunpack ok\n0018ok refs/heads/other\n0000", "000eunpack ok\n001fng refs/heads/topic denied\n0000", "0010unpack error0018ok refs/heads/topic\n0000"])
    assert.equal(await run(answer(body)), false, body);
  assert.equal(await run(answer("000eunpack ok\n0018ok refs/heads/topic\n0000", 403)), false);
  const never = (async () => assert.fail("no request expected")) as typeof fetch;
  for (const fields of [{ tip: "0".repeat(40) }, { tip: "main" }, { branch: "" }, { branch: "a\nb" }, { branch: "a b" }, { branch: "a\0b" }])
    assert.equal(await run(never, fields), false);
});
