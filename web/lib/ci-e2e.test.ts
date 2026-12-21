import test from "node:test";
import assert from "node:assert/strict";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo } from "./ci-runners.ts";
test("isolated CI domains are separated for secret and no-secret jobs", () => { const noSecret = deriveNoSecretRunnerRepo("workspace", "repo"); const secret = deriveSecretRunnerRepo("workspace", "repo", "app"); assert.notEqual(noSecret, secret); assert.match(noSecret, /^ci-[0-9a-f]{24}$/); });
