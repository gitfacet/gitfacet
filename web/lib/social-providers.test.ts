// "Continue with Google" is offered only when the server really registers the Google provider (#183):
// both settings are required, a half configuration counts as none, and the browser only gets booleans.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { enabledSocialProviders, githubProvider, googleProvider, socialProvidersConfig } from "./social-providers.ts";

const both = { GOOGLE_CLIENT_ID: "id.apps.googleusercontent.com", GOOGLE_CLIENT_SECRET: "s3cret" };
const github = { GITHUB_OAUTH_CLIENT_ID: "github-client", GITHUB_OAUTH_CLIENT_SECRET: "github-secret" };

test("Google is enabled and registered when both settings are set", () => {
  assert.deepEqual(enabledSocialProviders(both), { google: true, github: false });
  assert.deepEqual(socialProvidersConfig(both), { google: { clientId: both.GOOGLE_CLIENT_ID, clientSecret: both.GOOGLE_CLIENT_SECRET } });
});

test("no Google settings: no provider and no button", () => {
  assert.deepEqual(enabledSocialProviders({}), { google: false, github: false });
  assert.deepEqual(socialProvidersConfig({}), {});
});

test("only one of the two settings counts as not configured", () => {
  for (const env of [{ GOOGLE_CLIENT_ID: both.GOOGLE_CLIENT_ID }, { GOOGLE_CLIENT_SECRET: both.GOOGLE_CLIENT_SECRET }]) {
    assert.equal(googleProvider(env), null);
    assert.deepEqual(enabledSocialProviders(env), { google: false, github: false });
    assert.deepEqual(socialProvidersConfig(env), {});
  }
});

test("empty or blank settings count as missing", () => {
  assert.deepEqual(enabledSocialProviders({ GOOGLE_CLIENT_ID: "", GOOGLE_CLIENT_SECRET: "" }), { google: false, github: false });
  assert.deepEqual(enabledSocialProviders({ GOOGLE_CLIENT_ID: "  ", GOOGLE_CLIENT_SECRET: both.GOOGLE_CLIENT_SECRET }), { google: false, github: false });
});

test("GitHub is enabled only when both OAuth settings are set", () => {
  assert.deepEqual(githubProvider(github), { clientId: github.GITHUB_OAUTH_CLIENT_ID, clientSecret: github.GITHUB_OAUTH_CLIENT_SECRET });
  assert.deepEqual(socialProvidersConfig(github), { github: { clientId: github.GITHUB_OAUTH_CLIENT_ID, clientSecret: github.GITHUB_OAUTH_CLIENT_SECRET } });
  assert.deepEqual(enabledSocialProviders(github), { google: false, github: true });
  assert.equal(githubProvider({ GITHUB_OAUTH_CLIENT_ID: github.GITHUB_OAUTH_CLIENT_ID }), null);
  assert.equal(githubProvider({ GITHUB_OAUTH_CLIENT_SECRET: github.GITHUB_OAUTH_CLIENT_SECRET }), null);
  assert.equal(githubProvider({ GITHUB_OAUTH_CLIENT_ID: " ", GITHUB_OAUTH_CLIENT_SECRET: github.GITHUB_OAUTH_CLIENT_SECRET }), null);
});

test("what the pages receive carries no secret value", () => {
  const sent = JSON.stringify(enabledSocialProviders({ ...both, ...github }));
  assert.ok(!sent.includes(both.GOOGLE_CLIENT_ID) && !sent.includes(both.GOOGLE_CLIENT_SECRET));
  assert.ok(!sent.includes(github.GITHUB_OAUTH_CLIENT_ID) && !sent.includes(github.GITHUB_OAUTH_CLIENT_SECRET));
});

// The flag must be read per request: a page frozen at image build time (no GOOGLE_CLIENT_ID there)
// would silently drop the button in production. Every page that reads it forces dynamic rendering.
const app = join(import.meta.dirname, "..", "app");
const pages = (readdirSync(app, { recursive: true }) as string[]).filter((f) => /(^|\/)page\.tsx$/.test(f)).map((f) => join(app, f));
const readers = pages.filter((f) => readFileSync(f, "utf8").includes("enabledSocialProviders("));

test("the sign-in and sign-up pages read the server's providers", () => {
  const names = readers.map((f) => relative(app, f)).sort();
  assert.deepEqual(names, ["sign-in/[[...sign-in]]/page.tsx", "sign-up/[[...sign-up]]/page.tsx"]);
});

test("every page reading the providers is rendered per request, never at build time", () => {
  for (const f of readers) {
    assert.match(readFileSync(f, "utf8"), /^export const dynamic = "force-dynamic";$/m, `${relative(app, f)} must export dynamic = "force-dynamic"`);
  }
});
