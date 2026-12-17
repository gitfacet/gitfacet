import { test } from "node:test";
import assert from "node:assert/strict";
import { currentIdentityFromSession, oidcIdTokenClaims, requireActiveWorkspaceMembership, trustedAccountLinkingProviders } from "./oauth-membership.ts";

const user = { id: "user_ada", email: "ada@example.com", emailVerified: true };

test("currentIdentity rejects a Better Auth session after its last workspace membership is removed", async () => {
  const membership = async (userId: string) => userId !== user.id;
  assert.equal(await currentIdentityFromSession({ user }, membership), null);
});

test("currentIdentity keeps a verified identity while a workspace membership is active", async () => {
  const membership = async () => true;
  assert.deepEqual(await currentIdentityFromSession({ user }, membership), { sub: user.id, emails: [user.email] });
  assert.deepEqual(await currentIdentityFromSession({ user }, membership, "https://issuer.example"), { sub: user.id, emails: [user.email], iss: "https://issuer.example" });
});

test("OIDC ID-token issuance rejects a removed member before claims are returned", async () => {
  await assert.rejects(() => oidcIdTokenClaims(user, async () => false), /Active workspace membership required/);
  assert.deepEqual(await oidcIdTokenClaims(user, async () => true), { email: user.email, email_verified: true });
});

test("OIDC consent rejects a removed member even when the browser session is still valid", async () => {
  await assert.rejects(() => requireActiveWorkspaceMembership(user.id, async () => false), /Active workspace membership required/);
  await assert.doesNotReject(() => requireActiveWorkspaceMembership(user.id, async () => true));
});

test("GitHub stays out of Better Auth trusted account-linking providers", () => {
  assert.ok(!trustedAccountLinkingProviders.includes("github" as never));
});
