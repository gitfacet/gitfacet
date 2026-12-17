import { test } from "node:test";
import assert from "node:assert/strict";
import { parseDirectory } from "./parse.ts";

test("parseDirectory preserves the directory issuer", () => {
  assert.deepEqual(parseDirectory("version: 3\nidentities:\n  alice:\n    iss: https://issuer.example/\n    sub: user_alice\n"), [
    { name: "alice", type: "user", iss: "https://issuer.example/", sub: "user_alice", email: undefined, owner: undefined },
  ]);
});
