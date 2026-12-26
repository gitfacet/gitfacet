// Open sign-up, on the real Better Auth instance: anyone may create an account, and a GitFacet admin
// approves it (/admin) before it can create a workspace. Also what happens to a password chosen
// before the email was proved, and the Slack message about a new account.
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test, { after, afterEach, beforeEach, type TestContext } from "node:test";
import { addMember, addUser, addWorkspace, ADMIN_ORG, answer, api, authCall, count, emails, ORIGIN, pg, rows, server, sessionCookie, unique } from "./testing/api-v1.ts";

// After the test harness, which is what makes "server-only" and the database resolve.
const { claimEnrollment, createEnrollment, createEnrollmentIfNonePending, listPendingAccounts, revokeEnrollment } = await import("./server/enrollment.ts");
// Read when Better Auth is created, on its first use below.
Object.assign(process.env, { SLACK_BOT_TOKEN: "xoxb-test", GITHUB_OAUTH_CLIENT_ID: "github-client", GITHUB_OAUTH_CLIENT_SECRET: "github-secret" });
delete process.env.REQUEST_ACCESS_SLACK_CHANNEL;

// Next.js only answers these inside a request: `browserHeaders` stands for the request's.
let browserHeaders = new Headers();
(globalThis as { browserHeaders?: unknown }).browserHeaders = () => browserHeaders;
const NEXT: Record<string, string> = {
  "next/headers": "export const headers = async () => globalThis.browserHeaders(); export const cookies = async () => { throw new Error('no request'); };",
  "next/cache": "export const revalidatePath = () => {};",
};
const nextStubs = registerHooks({
  resolve: (specifier, context, next) =>
    NEXT[specifier] ? { shortCircuit: true, url: `data:text/javascript,${encodeURIComponent(NEXT[specifier])}` } : next(specifier, context),
});
const { approvePendingAccount } = await import("../app/admin/actions.ts");
after(() => nextStubs.deregister());

/** The person GitHub answers with, and whether GitHub checked their email. */
let githubUser = { id: 0, email: "", verified: false };
let slackMessages: { channel: string; text: string }[] = [];
let slackDown = false;
const realFetch = globalThis.fetch;
globalThis.fetch = async (input, init) => {
  const url = String(input instanceof Request ? input.url : input);
  if (url === "https://slack.com/api/chat.postMessage") {
    if (slackDown) throw new Error("Slack is down");
    slackMessages.push(JSON.parse(String(init?.body)));
    return Response.json({ ok: true });
  }
  if (url === "https://github.com/login/oauth/access_token") return Response.json({ access_token: "gho_test", token_type: "bearer", scope: "user:email" });
  if (url === "https://api.github.com/user") return Response.json({ id: githubUser.id, login: "octo", name: "Octo", email: githubUser.email });
  if (url === "https://api.github.com/user/emails") return Response.json([{ email: githubUser.email, primary: true, verified: githubUser.verified, visibility: null }]);
  throw new Error(`unexpected request to ${url}`);
};
after(() => { globalThis.fetch = realFetch; });

/** Lets the background notifications finish. */
const settle = () => new Promise((done) => setTimeout(done, 50));
beforeEach(() => { slackMessages = []; });
afterEach(settle);
const announced = async (email: string) => {
  await settle();
  return slackMessages.filter((m) => m.text.includes(email)).length;
};

const PASSWORDS = ["first-password-1", "second-password-2"];
const newEmail = () => `${unique("newcomer")}@example.com`;
const signUp = (email: string, password = PASSWORDS[0], name = "New Comer") => authCall("/sign-up/email", { email, password, name });
const signIn = async (email: string, password = PASSWORDS[0]) => (await authCall("/sign-in/email", { email, password })).status;
const verifyEmail = (email: string, otp = emails.get(email)) => authCall("/email-otp/verify-email", { email, otp });
const sendSignInCode = (email: string) => authCall("/email-otp/send-verification-otp", { email, type: "sign-in" });
const signInByCode = (email: string, otp = emails.get(email)) => authCall("/sign-in/email-otp", { email, otp });
const userOf = async (email: string) => (await rows<{ id: string; emailVerified: boolean }>(`SELECT id, "emailVerified" FROM "user" WHERE email = $1`, [email]))[0];
const passwordsOf = (userId: string) => count(`"account" WHERE "userId" = $1 AND "providerId" = 'credential'`, [userId]);
const providersOf = async (userId: string) => (await rows<{ key: string }>(`SELECT "providerId" || ':' || "accountId" AS key FROM "account" WHERE "userId" = $1 ORDER BY 1`, [userId])).map((a) => a.key.replace(`:${userId}`, ""));
const isPending = async (email: string) => (await listPendingAccounts()).some((a) => a.email === email);
const cookiesOf = (res: Response) => res.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
const wrong = (code: string) => (code === "000000" ? "000001" : "000000");

/** "Continue with GitHub", up to GitHub's answer. */
async function signInWithGithub() {
  const start = await authCall("/sign-in/social", { provider: "github", callbackURL: `${ORIGIN}/onboarding` });
  const state = new URL((await start.clone().json()).url).searchParams.get("state");
  return server.auth().handler(new Request(`${ORIGIN}/api/auth/callback/github?code=x&state=${state}`, { headers: { cookie: cookiesOf(start) } }));
}
const hasSession = (res: Response) => /session_token=[^;]/.test(cookiesOf(res));
const linkProvider = (userId: string, accountId: number, provider = "github") =>
  pg.query(`INSERT INTO "account" (id, "accountId", "providerId", "userId", "createdAt", "updatedAt") VALUES ($1, $2, $3, $4, now(), now())`, [unique("acc"), String(accountId), provider, userId]);
const addSession = async (userId: string) => {
  const token = unique("old-session");
  await pg.query(`INSERT INTO "session" (id, token, "userId", "expiresAt", "createdAt", "updatedAt") VALUES ($1, $2, $3, now() + interval '1 day', now(), now())`, [unique("ses"), token, userId]);
  return token;
};
const sessionsOf = async (userId: string) => (await rows<{ token: string }>(`SELECT token FROM "session" WHERE "userId" = $1`, [userId])).map((s) => s.token);

test("anyone signs up, waits for approval, then creates a workspace", async () => {
  const email = newEmail();
  const slug = unique("newco");
  const signedUp = await signUp(email);
  assert.equal(signedUp.status, 200, await signedUp.clone().text());
  assert.equal(await isPending(email), false, "an unproved email is not in the queue");
  assert.equal(await signIn(email), 403, "nor does it sign in");

  const verified = await verifyEmail(email);
  assert.equal(verified.status, 200);
  const cookie = cookiesOf(verified);
  const user = await userOf(email);
  const [pending] = (await listPendingAccounts()).filter((a) => a.email === email);
  assert.deepEqual({ ...pending, createdAt: pending.createdAt instanceof Date }, { id: user.id, email, name: "New Comer", createdAt: true });

  const create = () => authCall("/organization/create", { name: "New Co", slug }, { cookie });
  const refused = await answer(await create());
  assert.equal(refused.status, 403);
  assert.equal(await count(`"organization" WHERE slug = $1`, [slug]), 0);

  // The gateway's ID token takes a workspace: in a browser, and with gfct's --device.
  const consent = await authCall("/oauth2/consent", { accept: true, scope: "openid" }, { cookie });
  assert.equal(consent.status, 403);
  const device = await answer(await authCall("/device/code", new URLSearchParams({ client_id: "gfct", scope: "openid email profile" })));
  await server.auth().handler(new Request(`${ORIGIN}/api/auth/device?user_code=${device.body.user_code}`, { headers: { cookie } }));
  await authCall("/device/approve", { userCode: device.body.user_code }, { cookie });
  const tokens = await answer(await authCall("/oauth2/token", new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:device_code", device_code: device.body.device_code, client_id: "gfct" })));
  assert.notEqual(tokens.status, 200);
  assert.equal(tokens.body.id_token, undefined);

  await createEnrollment({ email, note: "", invitedBy: "admin@example.com" });
  assert.equal(await isPending(email), false);
  const created = await create();
  assert.equal(created.status, 200, await created.clone().text());
  assert.equal(await isPending(email), false, "a member of a workspace is not in the queue");
});

test("the queue leaves out members, invited and enrolled people, and unproved emails", async () => {
  const org = await addWorkspace(unique("queue"));
  const invite = (email: string, status = "pending", expires = "1 day") =>
    pg.query(
      `INSERT INTO "invitation" (id, "organizationId", email, role, status, "expiresAt", "createdAt", "inviterId") VALUES ($1, $2, $3, 'member', $4, now() + $5::interval, now(), 'user_admin')`,
      [unique("inv"), org, email.toUpperCase(), status, expires],
    );
  const [alone, unverified, member, invited, enrolled, turnedDown, lapsed] = await Promise.all(
    ["alone", "unverified", "member", "invited", "enrolled", "turneddown", "lapsed"].map((n) => addUser(unique(n), n !== "unverified")),
  );
  await addMember(member.id, org, "member");
  await invite(invited.email);
  await createEnrollment({ email: enrolled.email.toUpperCase(), note: "", invitedBy: "admin@example.com" });
  await invite(turnedDown.email, "rejected");
  await invite(lapsed.email, "pending", "-1 day");
  const { id: lapsedEnrollment } = await createEnrollment({ email: lapsed.email, note: "", invitedBy: "admin@example.com" });
  await pg.query("UPDATE workspace_enrollments SET expires_at = now() - interval '1 day' WHERE id = $1", [lapsedEnrollment]);

  const queue = new Set((await listPendingAccounts()).map((a) => a.id));
  assert.deepEqual([alone, unverified, member, invited, enrolled, turnedDown, lapsed].map((u) => queue.has(u.id)), [true, false, false, false, false, true, true]);
  assert.equal((await listPendingAccounts(1)).length, 1);
});

test("signing up twice before the email is proved keeps neither password", async () => {
  const email = newEmail();
  await signUp(email, PASSWORDS[0]);
  const { id } = await userOf(email);
  const firstCode = emails.get(email);
  emails.delete(email);
  assert.equal((await signUp(email, PASSWORDS[1])).status, 200);
  assert.ok(emails.get(email), "the second sign-up gets a code too");
  assert.notEqual(emails.get(email), firstCode);
  assert.equal(await passwordsOf(id), 0);

  assert.equal((await verifyEmail(email)).status, 200);
  assert.equal((await userOf(email)).emailVerified, true);
  for (const password of PASSWORDS) assert.equal(await signIn(email, password), 401);
  assert.equal(await announced(email), 1);
});

test("signing up with a verified email changes nothing", async () => {
  const email = newEmail();
  await signUp(email);
  await verifyEmail(email);
  const { id } = await userOf(email);
  const sessions = await count(`"session" WHERE "userId" = $1`, [id]);
  emails.delete(email);
  assert.equal((await signUp(email, PASSWORDS[1])).status, 200);
  assert.equal(emails.has(email), false);
  assert.equal(await count(`"session" WHERE "userId" = $1`, [id]), sessions);
  assert.deepEqual([await signIn(email, PASSWORDS[0]), await signIn(email, PASSWORDS[1])], [200, 401]);
});

test("proving the email with a sign-in code drops the password chosen before", async () => {
  const [browser, cli] = [newEmail(), newEmail()];
  await signUp(browser);
  await sendSignInCode(browser);
  assert.equal((await signInByCode(browser)).status, 200);

  await signUp(cli);
  await api("POST", "/auth/otp/start", { body: { email: cli, mode: "signup" } });
  assert.equal((await api("POST", "/auth/otp/verify", { body: { email: cli, code: emails.get(cli) } })).status, 200);

  for (const email of [browser, cli]) {
    const { id, emailVerified } = await userOf(email);
    assert.deepEqual([emailVerified, await passwordsOf(id), await signIn(email)], [true, 0, 401], email);
    assert.equal(await isPending(email), true);
    assert.equal(await announced(email), 1);
  }
});

test("proving the email through GitHub keeps that GitHub account and nothing else from before", async () => {
  const email = newEmail();
  await signUp(email);
  const { id } = await userOf(email);
  githubUser = { id: 1001, email, verified: true };
  await linkProvider(id, githubUser.id);
  await linkProvider(id, 2001);
  await linkProvider(id, 1001, "google");
  const before = await addSession(id);

  assert.equal(hasSession(await signInWithGithub()), true);
  assert.deepEqual([(await userOf(email)).emailVerified, await providersOf(id), await signIn(email)], [true, ["github:1001"], 401]);
  const sessions = await sessionsOf(id);
  assert.equal(sessions.length, 1, "the new session stays");
  assert.notEqual(sessions[0], before);
  assert.equal(await announced(email), 1);
  assert.equal(hasSession(await signInWithGithub()), true, "GitHub still signs in");
});

test("a GitHub account linked before the email was proved goes when a code proves it", async () => {
  const proofs: Record<string, (email: string) => Promise<number>> = {
    "/sign-in/email-otp": async (email) => {
      await sendSignInCode(email);
      return (await signInByCode(email)).status;
    },
    "/api/v1/auth/otp/verify": async (email) => {
      await api("POST", "/auth/otp/start", { body: { email, mode: "signup" } });
      return (await api("POST", "/auth/otp/verify", { body: { email, code: emails.get(email) } })).status;
    },
    "/email-otp/verify-email": async (email) => {
      await authCall("/email-otp/send-verification-otp", { email, type: "email-verification" });
      return (await verifyEmail(email)).status;
    },
  };
  for (const [index, [path, prove]] of Object.entries(proofs).entries()) {
    const email = newEmail();
    githubUser = { id: 1010 + index, email, verified: false };
    assert.equal(hasSession(await signInWithGithub()), true, path);
    const { id, emailVerified } = await userOf(email);
    assert.deepEqual([emailVerified, await providersOf(id)], [false, [`github:${githubUser.id}`]], path);
    const before = await sessionsOf(id);
    assert.equal(before.length, 1, path);

    assert.equal(await prove(email), 200, path);
    assert.deepEqual([(await userOf(email)).emailVerified, await providersOf(id)], [true, []], path);
    assert.equal((await sessionsOf(id)).includes(before[0]), false, path);
    assert.equal(hasSession(await signInWithGithub()), false, path);
    assert.equal(await announced(email), 1, path);
  }
});

test("the sign-up code keeps the password and drops a provider linked before it", async () => {
  const email = newEmail();
  await signUp(email);
  const { id } = await userOf(email);
  await linkProvider(id, 1020);
  const before = await addSession(id);
  assert.equal((await verifyEmail(email)).status, 200);
  assert.deepEqual(await providersOf(id), ["credential"]);
  assert.equal((await sessionsOf(id)).includes(before), false);
  assert.equal(await signIn(email), 200);
});

test("an email verified outside any endpoint drops every earlier way in", async () => {
  const { internalAdapter } = await server.auth().$context;
  for (const [index, verify] of [
    async (id: string) => internalAdapter.updateUser(id, { emailVerified: true }),
    async (_id: string, email: string) => internalAdapter.updateUserByEmail(email, { emailVerified: true }),
  ].entries()) {
    const email = newEmail();
    await signUp(email);
    const { id } = await userOf(email);
    await internalAdapter.updateUser(id, { name: "Renamed" });
    await linkProvider(id, 1030 + index);
    await addSession(id);
    assert.equal((await providersOf(id)).length, 2, "another change keeps them");
    await verify(id, email);
    assert.deepEqual([(await userOf(email)).emailVerified, await providersOf(id), await sessionsOf(id), await signIn(email)], [true, [], [], 401]);
    assert.equal(await announced(email), 1);
  }
});

test("an email stays unproved when its earlier password cannot be removed", async () => {
  const email = newEmail();
  await signUp(email);
  const { id } = await userOf(email);
  await pg.exec(`CREATE FUNCTION keep_accounts() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'no'; END $$;
    CREATE TRIGGER keep_accounts BEFORE DELETE ON "account" FOR EACH ROW EXECUTE FUNCTION keep_accounts()`);
  try {
    const { internalAdapter } = await server.auth().$context;
    await assert.rejects(internalAdapter.updateUser(id, { emailVerified: true }));
  } finally {
    await pg.exec(`DROP TRIGGER keep_accounts ON "account"; DROP FUNCTION keep_accounts`);
  }
  assert.equal((await userOf(email)).emailVerified, false);
  assert.equal(await announced(email), 0);
});

test("a single sign-up confirmed with its code keeps its password", async () => {
  const email = newEmail();
  await signUp(email);
  assert.equal((await verifyEmail(email)).status, 200);
  assert.equal(await signIn(email), 200);
  assert.equal(await announced(email), 1);
  const [{ channel, text }] = slackMessages;
  assert.equal(channel, "C0CU24RH2P2");
  assert.match(text, /New Comer/);
  assert.ok(text.includes(`${ORIGIN}/admin`));
});

test("a verified account keeps its sign-in methods and sessions, and is announced once, whatever it signs in with", async () => {
  const email = newEmail();
  await signUp(email);
  await verifyEmail(email);
  const { id } = await userOf(email);
  assert.equal(await announced(email), 1);

  githubUser = { id: 1002, email, verified: true };
  assert.equal(hasSession(await signInWithGithub()), true);
  const before = await sessionsOf(id);
  assert.equal(before.length, 2);

  await sendSignInCode(email);
  assert.equal((await signInByCode(email)).status, 200);
  await authCall("/email-otp/send-verification-otp", { email, type: "email-verification" });
  assert.equal((await verifyEmail(email)).status, 200);
  await api("POST", "/auth/otp/start", { body: { email } });
  assert.equal((await api("POST", "/auth/otp/verify", { body: { email, code: emails.get(email) } })).status, 200);
  assert.equal(hasSession(await signInWithGithub()), true);

  assert.deepEqual(await providersOf(id), ["credential", "github:1002"]);
  const now = new Set(await sessionsOf(id));
  assert.ok(before.every((token) => now.has(token)));
  assert.equal(await signIn(email), 200);
  assert.equal(await announced(email), 1);
});

test("a wrong sign-in code leaves the password of an unproved account alone", async () => {
  const email = newEmail();
  await signUp(email);
  const signUpCode = emails.get(email)!;
  await sendSignInCode(email);
  assert.notEqual((await signInByCode(email, wrong(emails.get(email)!))).status, 200);
  const { id, emailVerified } = await userOf(email);
  assert.deepEqual([emailVerified, await passwordsOf(id)], [false, 1]);
  assert.equal((await verifyEmail(email, signUpCode)).status, 200);
  assert.equal(await signIn(email), 200);
});

test("a GitHub account linked before the email was proved does not survive a sign-up with that email", async () => {
  const email = newEmail();
  githubUser = { id: 1003, email, verified: false };
  assert.equal(hasSession(await signInWithGithub()), true);
  const { id, emailVerified } = await userOf(email);
  assert.equal(emailVerified, false);

  await signUp(email);
  assert.equal(await count(`"session" WHERE "userId" = $1`, [id]), 0);
  assert.equal((await verifyEmail(email)).status, 200);
  assert.equal(hasSession(await signInWithGithub()), false);
});

test("accounts created verified, by code or with GitHub, are announced once", async () => {
  const [byCode, byGithub] = [newEmail(), newEmail()];
  await api("POST", "/auth/otp/start", { body: { email: byCode, mode: "signup" } });
  assert.equal((await api("POST", "/auth/otp/verify", { body: { email: byCode, code: emails.get(byCode), name: "Cy" } })).body.scope, "onboarding");
  githubUser = { id: 1004, email: byGithub, verified: true };
  assert.equal(hasSession(await signInWithGithub()), true);
  for (const email of [byCode, byGithub]) assert.deepEqual([await isPending(email), await announced(email)], [true, 1], email);
});

test("nobody is announced who has an invitation or an enrollment, or without a Slack token", async () => {
  const [invited, enrolled, quiet] = [newEmail(), newEmail(), newEmail()];
  await pg.query(
    `INSERT INTO "invitation" (id, "organizationId", email, role, status, "expiresAt", "createdAt", "inviterId") VALUES ($1, $2, $3, 'member', 'pending', now() + interval '1 day', now(), 'user_admin')`,
    [unique("inv"), ADMIN_ORG, invited],
  );
  await createEnrollment({ email: enrolled, note: "", invitedBy: "admin@example.com" });
  for (const email of [invited, enrolled]) {
    await signUp(email);
    assert.equal((await verifyEmail(email)).status, 200);
  }
  await settle();
  delete process.env.SLACK_BOT_TOKEN;
  try {
    await signUp(quiet);
    assert.equal((await verifyEmail(quiet)).status, 200);
    await settle();
  } finally {
    process.env.SLACK_BOT_TOKEN = "xoxb-test";
  }
  assert.deepEqual(slackMessages, []);
});

test("Slack being down does not get in the way, and a name cannot forge the message", async () => {
  const [down, odd] = [newEmail(), newEmail()];
  const errors: unknown[][] = [];
  const realError = console.error;
  console.error = (...args) => void errors.push(args);
  slackDown = true;
  try {
    await signUp(down);
    assert.equal((await verifyEmail(down)).status, 200);
    await settle();
  } finally {
    slackDown = false;
    console.error = realError;
  }
  assert.deepEqual(errors, [["pending account notification:", "Slack is down"]]);

  await signUp(odd, PASSWORDS[0], "<!channel>\n*Email:* boss@example.com");
  await verifyEmail(odd);
  assert.equal(await announced(odd), 1);
  assert.ok(slackMessages[0].text.includes("*Name:* &lt;!channel&gt; *Email:* boss@example.com\n"));
});

test("REQUEST_ACCESS_SLACK_CHANNEL receives the message when set", async () => {
  const email = newEmail();
  process.env.REQUEST_ACCESS_SLACK_CHANNEL = "C_REQUESTS";
  try {
    await signUp(email);
    await verifyEmail(email);
    assert.equal(await announced(email), 1);
  } finally {
    delete process.env.REQUEST_ACCESS_SLACK_CHANNEL;
  }
  assert.equal(slackMessages[0].channel, "C_REQUESTS");
});

test("only a GitFacet admin approves an account, once", async () => {
  const user = await addUser(unique("approved"));
  const boss = await addUser(unique("boss"));
  await addMember(boss.id, await addWorkspace(unique("bossco")), "owner");
  const enrollments = () => rows(`SELECT note, invited_by FROM workspace_enrollments WHERE email = $1`, [user.email]);

  for (const cookie of ["", await sessionCookie(user.email), await sessionCookie(boss.email)]) {
    browserHeaders = new Headers({ cookie });
    assert.deepEqual(await approvePendingAccount(user.email), { ok: false, error: "Not allowed." });
  }
  assert.deepEqual(await enrollments(), []);

  browserHeaders = new Headers({ cookie: await sessionCookie("admin@example.com") });
  assert.equal((await approvePendingAccount("nope")).ok, false);
  emails.delete(user.email);
  const approved = await approvePendingAccount(user.email);
  assert.equal(approved.ok, true, JSON.stringify(approved));
  assert.match(emails.get(user.email) ?? "", new RegExp(`^${ORIGIN}/enroll/`));
  assert.equal(await isPending(user.email), false);

  emails.delete(user.email);
  assert.deepEqual(await approvePendingAccount(user.email.toUpperCase()), { ok: true, message: `${user.email} is already approved.` });
  assert.equal(emails.has(user.email), false, "no second email");
  assert.deepEqual(await enrollments(), [{ note: "Approved self-signup", invited_by: "admin@example.com" }]);
});

/**
 * The in-process Postgres has a single session, where an advisory lock never blocks. Makes it block
 * as it does between two connections: until the transaction that holds it ends.
 */
function blockOnAdvisoryLocks(t: TestContext) {
  const { apiPool } = globalThis as unknown as { apiPool: { query: (sql: unknown, params?: unknown[]) => Promise<unknown> } };
  const { query } = apiPool;
  let last = Promise.resolve();
  let release = () => {};
  apiPool.query = async (sql, params) => {
    if (String(sql).includes("pg_advisory_xact_lock")) {
      const previous = last;
      const { promise, resolve } = Promise.withResolvers<void>();
      last = promise;
      await previous;
      release = resolve;
    }
    const result = await query(sql, params);
    if (sql === "COMMIT" || sql === "ROLLBACK") release();
    return result;
  };
  t.after(() => { apiPool.query = query; });
}

const approval = (email: string) => createEnrollmentIfNonePending({ email, note: "", invitedBy: "admin@example.com" });
const enrollmentsOf = (email: string) => count("workspace_enrollments WHERE lower(email) = lower($1)", [email]);

test("an email has one pending enrollment at a time, and gets another once it is revoked or used", async () => {
  const email = newEmail();
  const first = await approval(email);
  assert.equal(first?.email, email);
  assert.equal(await approval(email), null);
  assert.equal(await approval(email.toUpperCase()), null);
  assert.equal(await enrollmentsOf(email), 1);
  assert.ok(await approval(newEmail()), "another email is not held back");

  assert.equal(await revokeEnrollment(first.id), true);
  const second = await approval(email.toUpperCase());
  assert.ok(second);
  assert.equal(await approval(email), null);
  assert.equal(await claimEnrollment(email), second.id);
  assert.ok(await approval(email));
  assert.equal(await enrollmentsOf(email), 3);
});

test("approvals at the same time give one enrollment", async (t) => {
  blockOnAdvisoryLocks(t);
  const email = newEmail();
  const made = await Promise.all([email, email.toUpperCase(), email, email.toUpperCase()].map(approval));
  assert.equal(made.filter(Boolean).length, 1);
  assert.equal(await enrollmentsOf(email), 1);

  const user = await addUser(unique("twoadmins"));
  browserHeaders = new Headers({ cookie: await sessionCookie("admin@example.com") });
  const results = await Promise.all([approvePendingAccount(user.email), approvePendingAccount(user.email)]);
  assert.deepEqual(results.map((r) => r.ok && r.message).sort(), [`${user.email} is already approved.`, `${user.email} is approved, and we emailed them.`]);
  assert.equal(await enrollmentsOf(user.email), 1);
});
