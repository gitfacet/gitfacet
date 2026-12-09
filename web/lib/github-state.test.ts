import { test } from "node:test";
import assert from "node:assert/strict";
import { createClaim, createInstallState, verifyClaim, verifyInstallState } from "./github-state.ts";

const SECRET = "state-secret-0123456789abcdef0123456789";
const NOW = 1_800_000_000;

test("state valide accepté", () => {
  const { state, nonce } = createInstallState("user_a", "org_a", SECRET, NOW);
  const p = verifyInstallState(state, { secret: SECRET, nowSec: NOW + 10, cookieNonce: nonce, sessionUserId: "user_a" });
  assert.equal(p?.o, "org_a");
});

test("state refusé : signature fausse, échéance, utilisateur différent, cookie absent ou différent", () => {
  const { state, nonce } = createInstallState("user_a", "org_a", SECRET, NOW);
  const ok = { secret: SECRET, nowSec: NOW + 10, cookieNonce: nonce, sessionUserId: "user_a" };
  const [v, data, sig] = state.split(".");
  const forged = `${v}.${Buffer.from(JSON.stringify({ u: "user_a", o: "org_evil", n: nonce, e: NOW + 600 })).toString("base64url")}.${sig}`;
  assert.equal(verifyInstallState(forged, ok), null, "charge modifiée");
  assert.equal(verifyInstallState(`${v}.${data}.${sig.slice(0, -2)}AA`, ok), null, "signature fausse");
  assert.equal(verifyInstallState(state, { ...ok, secret: "x".repeat(40) }), null, "autre secret");
  assert.equal(verifyInstallState(state, { ...ok, nowSec: NOW + 601 }), null, "échéance");
  assert.equal(verifyInstallState(state, { ...ok, sessionUserId: "user_b" }), null, "autre utilisateur");
  assert.equal(verifyInstallState(state, { ...ok, cookieNonce: null }), null, "cookie absent");
  assert.equal(verifyInstallState(state, { ...ok, cookieNonce: "autre" }), null, "cookie différent");
  assert.equal(verifyInstallState(null, ok), null);
  assert.equal(verifyInstallState("v1.a.b.c", ok), null);
});

test("cookie de choix : signé, borné dans le temps, lié à l'utilisateur", () => {
  const c = createClaim("user_a", "org_a", [{ id: 5, login: "acme", type: "Organization" }], { id: 9, login: "alice" }, SECRET, NOW);
  assert.deepEqual(verifyClaim(c, { secret: SECRET, nowSec: NOW, sessionUserId: "user_a" })?.i, [5]);
  assert.equal(verifyClaim(c, { secret: SECRET, nowSec: NOW + 601, sessionUserId: "user_a" }), null);
  assert.equal(verifyClaim(c, { secret: SECRET, nowSec: NOW, sessionUserId: "user_b" }), null);
  assert.equal(verifyClaim(c.replace(/^c1/, "v1"), { secret: SECRET, nowSec: NOW, sessionUserId: "user_a" }), null);
});
