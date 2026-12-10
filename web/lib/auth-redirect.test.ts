// Post-auth destinations never leave the site and never loop back to an auth page.
import { test } from "node:test";
import assert from "node:assert/strict";
import { clerkMessage, safeRedirect } from "./auth-redirect.ts";

const O = "https://app.gitfacet.com";

test("same-origin paths are kept, everything else falls back", () => {
  assert.equal(safeRedirect(`${O}/team?x=1`, O, "/"), "/team?x=1");
  assert.equal(safeRedirect("/onboarding?step=repos", O, "/"), "/onboarding?step=repos");
  for (const raw of [null, "", "https://evil.com/team", "//evil.com", "/\\evil.com", "javascript:alert(1)", `${O}/sign-in`, "/sign-up?x", "/sso-callback"]) {
    const out = safeRedirect(raw, O, "/");
    assert.ok(out === "/" || (out.startsWith("/") && !out.startsWith("//") && !out.includes("evil")), `${raw} -> ${out}`);
  }
  assert.equal(safeRedirect("https://evil.com/team", O, "/fallback"), "/fallback");
  assert.equal(safeRedirect(`${O}/sign-in`, O, "/"), "/");
});

test("clerk error messages", () => {
  assert.equal(clerkMessage({ errors: [{ longMessage: "Password is incorrect." }] }), "Password is incorrect.");
  assert.equal(clerkMessage({ message: "boom" }), "boom");
  assert.equal(clerkMessage(null, "fallback"), "fallback");
});
