// Remembered onboarding access: same user and workspace only, short-lived, cleared on sign-out.
import { test } from "node:test";
import assert from "node:assert/strict";
import { ACCESS_MEMORY_TTL_MS, clearAccessMemory, recallAccess, rememberAccess, type AccessStorage } from "./access-memory.ts";

function memory(): AccessStorage & { map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => void map.set(k, String(v)),
    removeItem: (k) => void map.delete(k),
    key: (i) => [...map.keys()][i] ?? null,
    get length() {
      return map.size;
    },
  };
}

const ada = { userId: "user_ada", workspaceId: "ws1", repoId: "repo1" };
const T = 1_800_000_000_000;

test("shown back to the same user, workspace and repository", () => {
  const s = memory();
  rememberAccess(ada, "ada", s, T);
  assert.equal(recallAccess(ada, s, T + 1000), "ada");
});

test("never shown to another account, nor in another workspace", () => {
  const s = memory();
  rememberAccess(ada, "ada", s, T);
  assert.equal(recallAccess({ ...ada, userId: "user_bob" }, s, T + 1000), null);
  assert.equal(recallAccess({ ...ada, workspaceId: "ws2" }, s, T + 1000), null);
  assert.equal(recallAccess({ ...ada, userId: "" }, s, T + 1000), null);
});

test("sign-out forgets every remembered access, and only those", () => {
  const s = memory();
  rememberAccess(ada, "ada", s, T);
  rememberAccess({ ...ada, repoId: "repo2" }, "ada", s, T);
  s.setItem("other", "kept");
  clearAccessMemory(s);
  assert.equal(recallAccess(ada, s, T + 1000), null);
  assert.equal(recallAccess({ ...ada, repoId: "repo2" }, s, T + 1000), null);
  assert.deepEqual([...s.map.keys()], ["other"]);
});

test("too old: no longer shown as confirmed, and dropped", () => {
  const s = memory();
  rememberAccess(ada, "ada", s, T);
  assert.equal(recallAccess(ada, s, T + ACCESS_MEMORY_TTL_MS), "ada");
  assert.equal(recallAccess(ada, s, T + ACCESS_MEMORY_TTL_MS + 1), null);
  assert.equal(s.map.size, 0);
});

test("a check that is no longer ready forgets it; bad entries are ignored", () => {
  const s = memory();
  rememberAccess(ada, "ada", s, T);
  rememberAccess(ada, null, s, T);
  assert.equal(recallAccess(ada, s, T), null);
  s.setItem("gitfacet:access:user_ada:ws1:repo1", "not json");
  assert.equal(recallAccess(ada, s, T), null);
  assert.equal(recallAccess(ada, null, T), null);
});
