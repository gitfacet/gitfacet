import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { createServer, type IncomingHttpHeaders } from "node:http";
import type { AddressInfo } from "node:net";
import test, { after, before } from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { directoryName, type Entry } from "./acl.ts";
import { buildModel } from "./model.ts";
import type { Queryable } from "./server/db.ts";
import {
  createWebhook, deleteWebhook, deliverWebhook, emitCiRun, emitRepoChange, getWebhook, listDeliveries, listWebhooks, redeliver, sendTestDelivery, updateWebhook,
  type AccessDeps, type DeliveryTarget, type WebhookInput,
} from "./server/webhooks.ts";
import { webhookCollection, webhookDeliveries, webhookItem, type WebhookSettingsDeps } from "./webhook-settings.ts";
import {
  decryptWebhookSecret, encryptWebhookSecret, eventsForChange, isPublicAddress, mayAnnounce, newWebhookSecret, parseWebhookUrl, pingPayload, resolveDestination,
  signWebhook, verifyWebhook, webhookDataSchema, webhookKey, WebhookError, type AclSnapshot, type RepoChange,
} from "./webhooks.ts";

const refused = (code: string) => (error: unknown) => error instanceof WebhookError && error.code === code;
const KEY = webhookKey({ WEBHOOK_SECRET_KEY: "k".repeat(32) });
const key = () => KEY;

// ---------------------------------------------------------------------------
// Destination.
// ---------------------------------------------------------------------------

const PRIVATE = [
  "127.0.0.1", "127.255.255.254", "10.0.0.1", "10.255.255.255", "172.16.0.1", "172.31.255.255", "192.168.1.1", "100.64.0.1", "100.127.255.255",
  "169.254.169.254", "0.0.0.0", "0.1.2.3", "224.0.0.1", "255.255.255.255", "198.18.0.1", "192.0.2.1",
  "::1", "::", "fe80::1", "febf::1", "fc00::1", "fd12:3456::1", "ff02::1",
  "::ffff:127.0.0.1", "::ffff:7f00:1", "::ffff:10.0.0.1", "::ffff:169.254.169.254", "::ffff:8.8.8.8", "::127.0.0.1",
  "64:ff9b::7f00:1", "2002:7f00:1::", "2001:db8::1", "2001::1", "not-an-ip", "",
];

test("private, reserved and mapped addresses are refused, public ones accepted", () => {
  for (const address of PRIVATE) assert.equal(isPublicAddress(address), false, address);
  for (const address of ["8.8.8.8", "172.15.255.255", "172.32.0.1", "100.63.255.255", "100.128.0.1", "2606:4700::1111", "2a00:1450:4007::1"]) {
    assert.equal(isPublicAddress(address), true, address);
  }
});

test("URLs: https only, no credentials, no private literal in any notation", () => {
  assert.equal(parseWebhookUrl("https://hooks.example.com/a?b=c").hostname, "hooks.example.com");
  for (const url of ["http://example.com", "ftp://example.com", "file:///etc/passwd", "https://user:pw@example.com", "https://user@example.com", "https://example.com/#x", "nope", `https://example.com/${"a".repeat(2048)}`]) {
    assert.throws(() => parseWebhookUrl(url), refused("invalid_url"), url);
  }
  for (const host of [
    "127.0.0.1", "2130706433", "0x7f.1", "0177.0.0.1", "127.1", "169.254.169.254", "[::1]", "[::ffff:127.0.0.1]", "[::ffff:a9fe:a9fe]", "[fd00::1]",
    "localhost", "localhost.", "a.localhost", "db.railway.internal", "printer.local", "intranet",
  ]) assert.throws(() => parseWebhookUrl(`https://${host}/`), refused("address_blocked"), host);
  assert.throws(() => parseWebhookUrl("http://10.0.0.1/", { allowInsecureLocal: true }), refused("address_blocked"), "the test option opens loopback only");
});

test("DNS: one private answer refuses the host, no answer refuses it too", async () => {
  const url = parseWebhookUrl("https://hooks.example.com/");
  const answers = (...ips: string[]) => async () => ips.map((address) => ({ address, family: address.includes(":") ? 6 : 4 }));
  assert.deepEqual(await resolveDestination(url, answers("93.184.216.34")), { address: "93.184.216.34", family: 4 });
  for (const ip of PRIVATE.filter(Boolean)) await assert.rejects(resolveDestination(url, answers("93.184.216.34", ip)), refused("address_blocked"), ip);
  await assert.rejects(resolveDestination(url, answers()), refused("dns_failed"));
  await assert.rejects(resolveDestination(url, async () => { throw new Error("ENOTFOUND"); }), refused("dns_failed"));
});

// ---------------------------------------------------------------------------
// Signature and envelope.
// ---------------------------------------------------------------------------

test("signature covers the body and the timestamp", () => {
  const headers = (timestamp: number, signature: string) => new Headers({ "x-gitfacet-timestamp": String(timestamp), "x-gitfacet-signature-256": signature });
  // Computed with: printf '1700000000.{}' | openssl dgst -sha256 -hmac secret
  const signature = signWebhook("secret", 1_700_000_000, "{}");
  assert.equal(signature, "sha256=b8569b78799ff9e3cbff0fc2d63a33a2b57f3282abd07c37ae5e8e7d79a5f163");
  assert.equal(verifyWebhook("secret", headers(1_700_000_000, signature), "{}", 1_700_000_010), true);
  assert.equal(verifyWebhook("other", headers(1_700_000_000, signature), "{}", 1_700_000_010), false);
  assert.equal(verifyWebhook("secret", headers(1_700_000_000, signature), "{ }", 1_700_000_010), false);
  assert.equal(verifyWebhook("secret", headers(1_700_000_001, signature), "{}", 1_700_000_010), false, "the timestamp is signed");
  assert.equal(verifyWebhook("secret", headers(1_700_000_000, signature), "{}", 1_700_000_301), false, "an old request is a replay");
});

test("secret envelope: random IV, authenticated, bound to its webhook and its key", () => {
  const secret = newWebhookSecret();
  const envelope = encryptWebhookSecret(KEY, "a", secret);
  assert.equal(decryptWebhookSecret(KEY, "a", envelope), secret);
  assert.ok(!envelope.includes(secret));
  assert.notEqual(envelope, encryptWebhookSecret(KEY, "a", secret));
  assert.equal(Buffer.from(envelope.split(".")[1], "base64url").length, 12);
  const flipped = envelope.split(".");
  flipped[3] = Buffer.from(Buffer.from(flipped[3], "base64url").map((b, i) => (i ? b : b ^ 1))).toString("base64url");
  const shortTag = envelope.split(".");
  shortTag[2] = Buffer.from(shortTag[2], "base64url").subarray(0, 4).toString("base64url");
  for (const [k, id, value] of [
    [KEY, "b", envelope], [webhookKey({ BETTER_AUTH_SECRET: "z".repeat(32) }), "a", envelope],
    [KEY, "a", flipped.join(".")], [KEY, "a", shortTag.join(".")], [KEY, "a", secret], [KEY, "a", ""],
  ] as const) assert.throws(() => decryptWebhookSecret(k, id, value), refused("secret_unavailable"));
  assert.throws(() => webhookKey({}), refused("secret_unavailable"));
  assert.throws(() => webhookKey({ WEBHOOK_SECRET_KEY: "short" }), refused("secret_unavailable"));
});

// ---------------------------------------------------------------------------
// Rights. agent-bot reads /app and /shared. alice reads everything, carol reads /app only.
// ---------------------------------------------------------------------------

const SHA = "a".repeat(40);
const FILES: Record<string, string> = {
  ".permissions": "version: 2\ngrants:\n  alice: admin\n",
  ".org/identities.yaml": [
    "version: 3", "identities:",
    "  alice:", "    type: user", "    sub: user_alice",
    "  carol:", "    type: user", "    sub: user_carol",
    "  agent-bot:", "    type: service", "    sub: mch_bot", "    owner: alice", "",
  ].join("\n"),
  "app/.permissions": "version: 2\ngrants:\n  agent-bot: read\n  carol: read\nfiles:\n  private.md:\n    inherit: false\n    grants:\n      alice: read\n",
  "app/main.ts": "x",
  "app/private.md": "x",
  "shared/.permissions": "version: 2\ngrants:\n  \"@all\": read\n",
  "shared/a.md": "x",
  "finance/.permissions": "version: 2\ngrants:\n  carol: read\n",
  "finance/acquisition.md": "x",
};

async function snapshot(files: Record<string, string> = FILES, sha = SHA): Promise<AclSnapshot> {
  const entries: Entry[] = Object.keys(files).map((path) => ({ path, type: "file" }));
  for (const dir of new Set(Object.keys(files).flatMap((p) => p.split("/").slice(0, -1).map((_, i, all) => all.slice(0, i + 1).join("/"))))) entries.push({ path: dir, type: "dir" });
  return { sha, model: await buildModel(entries, async (path) => files[path]) };
}

const bot = { service: "agent-bot", person: "alice" };
const push = (paths: string[], headSha = SHA) => ({ event: "push" as const, paths, headSha });

test("an event is announced only when every path is readable by the agent and by the admin", async () => {
  const acl = await snapshot();
  assert.equal(mayAnnounce(acl, bot, push(["app/main.ts", "shared/a.md"])), true);
  assert.equal(mayAnnounce(acl, bot, push(["app/main.ts", "finance/acquisition.md"])), false, "one hidden path is enough");
  assert.equal(mayAnnounce(acl, bot, push(["app/private.md"])), false, "file rule");
  assert.equal(mayAnnounce(acl, bot, push(["app/new.ts"])), true, "deleted file under unchanged rules");
  const all = await snapshot({ ...FILES, ".permissions": "version: 2\ngrants:\n  alice: admin\n  agent-bot: read\n" });
  assert.equal(mayAnnounce(all, bot, push(["finance/acquisition.md"])), true);
  assert.equal(mayAnnounce(all, { service: "agent-bot", person: "carol" }, push(["app/.permissions", ".permissions"])), false, "an admin cannot borrow the agent's rights");
});

test("any doubt suppresses the event", async () => {
  const acl = await snapshot();
  assert.equal(mayAnnounce(null, bot, push(["app/main.ts"])), false, "no rules");
  assert.equal(mayAnnounce(acl, bot, push([])), false, "nothing to judge");
  assert.equal(mayAnnounce(acl, { service: "agent-bot", person: null }, push(["app/main.ts"])), false, "admin gone");
  assert.equal(mayAnnounce(acl, { service: "agent-ghost", person: "alice" }, push(["shared/a.md"])), false, "@all must not match an undeclared agent");
  assert.equal(mayAnnounce(acl, { service: "alice", person: "alice" }, push(["shared/a.md"])), false, "a person is not a service account");
  const broken = await snapshot({ ...FILES, "app/.permissions": "version: 2\ngrants:\n  agent-bot: read\n  carol: owner\n" });
  assert.equal(mayAnnounce(broken, bot, push(["app/main.ts"])), false, "malformed rules on the path");
  assert.equal(mayAnnounce(broken, bot, push(["shared/a.md"])), true, "malformed rules elsewhere");
});

test("a hidden folder deleted together with its rules is not announced", async () => {
  // The push removed finance/ and its .permissions, then opened the root to everyone.
  const { "finance/.permissions": _rules, "finance/acquisition.md": _file, ...rest } = FILES;
  const acl = await snapshot({ ...rest, ".permissions": "version: 2\ngrants:\n  alice: admin\n  \"@all\": read\n" });
  assert.equal(mayAnnounce(acl, bot, push(["finance/acquisition.md", "finance/.permissions"])), false);
  assert.equal(mayAnnounce(acl, bot, push(["finance/acquisition.md"], "b".repeat(40))), false, "the default branch moved on since");
  assert.equal(mayAnnounce(acl, bot, { event: "push", paths: ["finance/acquisition.md"] }), false, "redelivery: commit unknown");
  assert.equal(mayAnnounce(acl, bot, push(["finance/acquisition.md", ".org/groups/eng.yaml"])), false, "a group moved in the same push");
});

test("event payloads accept listed fields only", () => {
  assert.throws(() => webhookDataSchema.parse({ event: "push", branch: "main", paths: ["a"], message: "secret plan" }));
  assert.throws(() => webhookDataSchema.parse({ event: "pull_request", action: "opened", number: 1, branch: "x", paths: ["a"], title: "secret plan" }));
  assert.throws(() => webhookDataSchema.parse({ event: "release", branch: "main", paths: ["a"] }));
  assert.deepEqual(eventsForChange({ trigger: "push:main", branch: "main", paths: ["app/.permissions", "app/main.ts"], headSha: SHA }).map((e) => [e.event, "paths" in e && e.paths]), [
    ["push", ["app/.permissions", "app/main.ts"]], ["permissions", ["app/.permissions"]],
  ]);
});

// ---------------------------------------------------------------------------
// Database and delivery, against a local receiver.
// ---------------------------------------------------------------------------

const workspaceId = randomUUID();
const otherWorkspace = randomUUID();
const repo = { id: randomUUID(), name: "acme/app" };
const pg = new PGlite();
const db: Queryable = { query: (sql: string, values: unknown[] = []) => pg.query(sql, values) } as unknown as Queryable;
type Received = { url: string; headers: IncomingHttpHeaders; body: string };
let received: Received[] = [];
const receiver = createServer((req, res) => {
  let body = "";
  req.on("data", (chunk) => (body += chunk));
  req.on("end", () => {
    received.push({ url: req.url ?? "", headers: req.headers, body });
    if (req.url === "/slow") return;
    if (req.url === "/redirect") return void res.writeHead(302, { Location: "/ok" }).end();
    res.writeHead(req.url === "/broken" ? 500 : 204).end();
  });
});
let base = "";
const local = { allowInsecureLocal: true, timeoutMs: 2_000 };
let acl: AclSnapshot | null = null;
const access: AccessDeps = {
  acl: async () => acl,
  personName: async (userId, { model }) => directoryName(model.org, userId, []),
};
const deps = { db, key, access, options: local };

before(async () => {
  await new Promise<void>((ready) => receiver.listen(0, "127.0.0.1", ready));
  base = `http://127.0.0.1:${(receiver.address() as AddressInfo).port}`;
  await pg.exec("CREATE TABLE workspaces (id uuid PRIMARY KEY); CREATE TABLE workspace_repos (id uuid, workspace_id uuid, PRIMARY KEY (id, workspace_id))");
  await pg.exec(readFileSync(new URL("../db/migrations/0020_webhooks_and_audit_log.sql", import.meta.url), "utf8"));
  await pg.query("INSERT INTO workspaces VALUES ($1),($2)", [workspaceId, otherWorkspace]);
  await pg.query("INSERT INTO workspace_repos VALUES ($1,$2)", [repo.id, workspaceId]);
  acl = await snapshot();
});
after(async () => {
  receiver.closeAllConnections();
  receiver.close();
  await pg.close();
});

async function hook(path = "/ok", input: Partial<WebhookInput> = {}, userId = "user_alice") {
  await pg.query("DELETE FROM workspace_webhooks");
  received = [];
  const created = await createWebhook(db, KEY, workspaceId, userId, { repo_id: null, url: base + path, as_identity: "agent-bot", events: ["push", "branch", "pull_request", "ci_run", "permissions"], enabled: true, ...input });
  assert.ok(created);
  return created;
}
const target = async (id: string) => (await pg.query<DeliveryTarget>("SELECT * FROM workspace_webhooks WHERE id=$1", [id])).rows[0];
const change = (paths: string[], extra: Partial<RepoChange> = {}): RepoChange => ({ trigger: "push:main", branch: "main", paths, headSha: SHA, ...extra });
const attempts = async () => (await pg.query<{ n: number }>("SELECT count(*)::int AS n FROM webhook_deliveries")).rows[0].n;

test("the secret is stored encrypted and never read back", async () => {
  const { webhook, secret } = await hook();
  const stored = JSON.stringify((await pg.query("SELECT * FROM workspace_webhooks")).rows);
  assert.ok(!stored.includes(secret));
  assert.equal(decryptWebhookSecret(KEY, webhook.id, (await target(webhook.id)).secret_ciphertext), secret);
  for (const value of [webhook, await getWebhook(db, workspaceId, webhook.id), await listWebhooks(db, workspaceId), await updateWebhook(db, workspaceId, webhook.id, "user_alice", { enabled: false })]) {
    assert.doesNotMatch(JSON.stringify(value), /whsec_|ciphertext|v1\./);
    assert.match(JSON.stringify(value), /"has_secret":true/);
  }
  await assert.rejects(pg.query("UPDATE workspace_webhooks SET as_identity='alice'"), /check constraint/);
});

test("webhooks are invisible to and unchangeable from another workspace", async () => {
  const { webhook } = await hook();
  assert.deepEqual(await listWebhooks(db, otherWorkspace), []);
  assert.equal(await getWebhook(db, otherWorkspace, webhook.id), null);
  assert.equal(await updateWebhook(db, otherWorkspace, webhook.id, "user_eve", { url: "https://evil.example.com/" }), null);
  assert.equal(await deleteWebhook(db, otherWorkspace, webhook.id), false);
  assert.equal(await sendTestDelivery(deps, otherWorkspace, webhook.id), null);
  assert.deepEqual(await listDeliveries(db, otherWorkspace, webhook.id), []);
});

test("a delivery arrives signed, with the documented headers", async () => {
  const { webhook, secret } = await hook();
  const delivery = await sendTestDelivery(deps, workspaceId, webhook.id);
  assert.equal(delivery?.status, "success");
  assert.equal(delivery?.http_status, 204);
  const [{ headers, body }] = received;
  assert.equal(headers["x-gitfacet-event"], "ping");
  assert.equal(headers["x-gitfacet-delivery"], delivery?.delivery_id);
  assert.equal(verifyWebhook(secret, new Headers(headers as Record<string, string>), body, Date.now() / 1000), true);
});

test("redirects, errors and silence fail; the history says why in a fixed word", async () => {
  for (const [path, error, status] of [["/redirect", "redirect_refused", 302], ["/broken", "http_error", 500], ["/slow", "timeout", null]] as const) {
    const { webhook } = await hook(path);
    const delivery = await deliverWebhook(db, key, await target(webhook.id), pingPayload(workspaceId), { ...local, timeoutMs: 400 });
    assert.deepEqual([delivery.status, delivery.error, delivery.http_status], ["failed", error, status]);
    assert.equal(received.length, 1, "a redirect is not followed");
  }
});

test("DNS rebinding: the host is resolved once and the checked address is the one contacted", async () => {
  const { webhook } = await hook();
  const port = new URL(base).port;
  await updateWebhook(db, workspaceId, webhook.id, "user_alice", { url: `http://rebind.example.com:${port}/ok` });
  let lookups = 0;
  const resolver = async () => (lookups++ ? [{ address: "169.254.169.254", family: 4 }] : [{ address: "127.0.0.1", family: 4 }]);
  const first = await deliverWebhook(db, key, await target(webhook.id), pingPayload(workspaceId), { ...local, resolver });
  assert.equal(first.status, "success");
  assert.equal(lookups, 1);
  assert.equal(received[0].headers.host, `rebind.example.com:${port}`);
  const second = await deliverWebhook(db, key, await target(webhook.id), pingPayload(workspaceId), { ...local, resolver });
  assert.deepEqual([second.status, second.error, received.length], ["failed", "address_blocked", 1]);
});

test("a stored private destination is refused at delivery time without the test option", async () => {
  const { webhook } = await hook();
  const plain = await deliverWebhook(db, key, await target(webhook.id), pingPayload(workspaceId));
  assert.deepEqual([plain.error, received.length], ["invalid_url", 0]);
  await updateWebhook(db, workspaceId, webhook.id, "user_alice", { url: "https://hooks.example.com/" });
  const rebound = await deliverWebhook(db, key, await target(webhook.id), pingPayload(workspaceId), { resolver: async () => [{ address: "10.0.0.5", family: 4 }] });
  assert.equal(rebound.error, "address_blocked");
});

test("a readable push is announced with its paths and nothing else", async () => {
  await hook();
  await emitRepoChange(deps, workspaceId, repo, change(["app/main.ts"]));
  assert.equal(received.length, 1);
  const { created_at: _at, ...payload } = JSON.parse(received[0].body);
  assert.deepEqual(payload, { event: "push", workspace: { id: workspaceId }, repository: repo, data: { branch: "main", paths: ["app/main.ts"] } });
  assert.ok(!received[0].body.includes(SHA), "a commit id commits to hidden content");
});

test("a hidden path silences every event type, on the wire and in the history", async () => {
  const { webhook } = await hook();
  for (const paths of [["finance/acquisition.md"], ["app/main.ts", "finance/acquisition.md"], ["app/.permissions", "finance/.permissions"]]) {
    for (const trigger of ["push:main", "push:branch", "pull_request"] as const) {
      await emitRepoChange(deps, workspaceId, repo, change(paths, { trigger, branch: "acquisition-plan", prNumber: 7 }));
    }
  }
  const run = { event: "ci_run" as const, job_id: "J", job_name: "close-the-deal", conclusion: "success" as const, branch: "main" };
  await emitCiRun(deps, workspaceId, repo, { ...run, folders: ["finance"] });
  await emitCiRun(deps, workspaceId, repo, { ...run, folders: ["app", "finance"] });
  assert.deepEqual(received, []);
  assert.equal(await attempts(), 0);
  assert.deepEqual(await listDeliveries(db, workspaceId, webhook.id), []);
  await emitCiRun(deps, workspaceId, repo, { ...run, folders: ["app"] });
  assert.equal(received.length, 1, "control: the same event in a readable folder is sent");
});

test("SEC-29: an admin without rights on a path gets nothing about it, whatever the agent can read", async () => {
  const paths = ["shared/a.md"];
  await hook("/ok", {}, "user_carol");
  await emitRepoChange(deps, workspaceId, repo, change(["app/main.ts"]));
  assert.equal(received.length, 1, "control: carol and the agent both read /app");
  acl = await snapshot({ ...FILES, "shared/.permissions": "version: 2\ngrants:\n  agent-bot: read\n" });
  try {
    await emitRepoChange(deps, workspaceId, repo, change(paths));
    assert.equal(received.length, 1, "only the agent reads /shared now");
    await hook("/ok", {}, "user_unknown");
    await emitRepoChange(deps, workspaceId, repo, change(["app/main.ts"]));
    assert.equal(received.length, 0, "an admin absent from the directory");
  } finally {
    acl = await snapshot();
  }
});

test("rules that cannot be read suppress every event", async () => {
  await hook();
  const failing = (over: Partial<AccessDeps>) => ({ ...deps, access: { ...access, ...over } });
  await emitRepoChange(failing({ acl: async () => null }), workspaceId, repo, change(["app/main.ts"]));
  await emitRepoChange(failing({ acl: async () => { throw new Error("GitHub down"); } }), workspaceId, repo, change(["app/main.ts"]));
  await emitRepoChange(failing({ personName: async () => null }), workspaceId, repo, change(["app/main.ts"]));
  await emitRepoChange(deps, workspaceId, repo, change([]));
  assert.deepEqual([received.length, await attempts()], [0, 0]);
});

test("the rules are read once per change, and each webhook is still judged on its own readers", async () => {
  await hook();
  const add = (user: string) => createWebhook(db, KEY, workspaceId, user, { url: `${base}/ok`, as_identity: "agent-bot", repo_id: null, events: ["push", "permissions"], enabled: true });
  await add("user_alice");
  await add("user_unknown");
  let reads = 0;
  const counting = (read: AccessDeps["acl"]) => ({ ...deps, access: { ...access, acl: (id: string) => { reads++; return read(id); } } });

  await emitRepoChange(counting(access.acl), workspaceId, repo, change(["app/.permissions"]));
  assert.equal(reads, 1, "three webhooks, two events");
  assert.equal(received.length, 4, "both events for the two webhooks saved by a reader, none for the third");

  await emitRepoChange(counting(access.acl), workspaceId, repo, change(["app/main.ts"]));
  assert.equal(reads, 2, "the next change reads the rules again");

  const sent = received.length;
  await emitRepoChange(counting(async () => { throw new Error("GitHub down"); }), workspaceId, repo, change(["app/.permissions"]));
  assert.deepEqual([reads, received.length], [3, sent], "one failed reading suppresses everything");
});

test("paused, unsubscribed and other-repository webhooks receive nothing", async () => {
  for (const input of [{ enabled: false }, { events: ["ci_run" as const] }]) {
    await hook("/ok", input);
    await emitRepoChange(deps, workspaceId, repo, change(["app/main.ts"]));
    assert.equal(received.length, 0);
  }
  await hook("/ok", { repo_id: repo.id });
  await emitRepoChange(deps, workspaceId, { id: randomUUID(), name: "acme/other" }, change(["app/main.ts"]));
  assert.equal(received.length, 0);
});

test("a redelivery keeps its id and is judged again on today's rules", async () => {
  const { webhook } = await hook();
  await emitRepoChange(deps, workspaceId, repo, change(["app/main.ts"]));
  const [sent] = await listDeliveries(db, workspaceId, webhook.id);
  const again = await redeliver(deps, workspaceId, webhook.id, sent.id);
  assert.equal(again?.delivery_id, sent.delivery_id);
  assert.deepEqual(JSON.parse(received[1].body), JSON.parse(received[0].body));
  acl = await snapshot({ ...FILES, "app/.permissions": "version: 2\ngrants:\n  carol: read\n" });
  try {
    assert.equal(await redeliver(deps, workspaceId, webhook.id, sent.id), null, "the agent lost its right");
    assert.equal(received.length, 2);
  } finally {
    acl = await snapshot();
  }
  assert.equal(await redeliver(deps, workspaceId, webhook.id, randomUUID()), null);
});

test("history keeps the latest 100 attempts of each webhook", async () => {
  const { webhook } = await hook();
  await pg.query(
    `INSERT INTO webhook_deliveries (webhook_id, workspace_id, event, delivery_id, payload, status, attempted_at)
     SELECT $1, $2, 'old', gen_random_uuid(), '{}', 'success', now() - n * interval '1 minute' FROM generate_series(1, 120) n`,
    [webhook.id, workspaceId],
  );
  await sendTestDelivery(deps, workspaceId, webhook.id);
  assert.equal(await attempts(), 100);
  assert.equal((await listDeliveries(db, workspaceId, webhook.id))[0].event, "ping");
});

// ---------------------------------------------------------------------------
// Admin routes.
// ---------------------------------------------------------------------------

const APP = "https://gitfacet.test";
type Audit = { action: string; id: string; metadata?: Record<string, unknown> };
function settings(role: string | null, audits: Audit[] = []): WebhookSettingsDeps {
  return {
    session: role ? { userId: "user_alice", orgId: "org_1", orgRole: role } : null,
    appUrl: APP,
    workspaceId: async () => workspaceId,
    ownsRepo: async (_org, id) => id === repo.id,
    list: (ws) => listWebhooks(db, ws),
    get: (ws, id) => getWebhook(db, ws, id),
    create: (ws, user, input) => createWebhook(db, KEY, ws, user, input),
    update: (ws, id, user, patch) => updateWebhook(db, ws, id, user, patch),
    remove: (ws, id) => deleteWebhook(db, ws, id),
    deliveries: (ws, id) => listDeliveries(db, ws, id),
    test: (ws, id) => sendTestDelivery(deps, ws, id),
    redeliver: (ws, id, row) => redeliver(deps, ws, id, row),
    audit: async (action, id, metadata) => void audits.push({ action, id, metadata }),
  };
}
const request = (method: string, body?: unknown, origin: string | null = APP) => new Request(`${APP}/api/org/workspace/webhooks`, {
  method,
  headers: { ...(origin ? { origin } : {}), ...(body === undefined ? {} : { "content-type": "application/json" }) },
  ...(body === undefined ? {} : { body: JSON.stringify(body) }),
});
const valid = { url: "https://hooks.example.com/T0KEN-in-path", as_identity: "agent-bot", events: ["push"] };

test("routes: admins only, same-origin writes only", async () => {
  const { webhook } = await hook();
  const calls = (d: WebhookSettingsDeps, origin: string | null) => [
    webhookCollection(request("POST", valid, origin), d), webhookItem(request("PATCH", { enabled: false }, origin), webhook.id, d),
    webhookItem(request("DELETE", undefined, origin), webhook.id, d), webhookDeliveries(request("POST", { action: "test" }, origin), webhook.id, d),
  ];
  const reads = (d: WebhookSettingsDeps) => [webhookCollection(request("GET"), d), webhookItem(request("GET"), webhook.id, d), webhookDeliveries(request("GET"), webhook.id, d)];
  for (const role of [null, "org:member"]) {
    for (const r of await Promise.all([...calls(settings(role), APP), ...reads(settings(role))])) assert.equal(r.status, 403);
  }
  for (const origin of [null, "https://evil.example.com"]) {
    for (const r of await Promise.all(calls(settings("org:admin"), origin))) assert.deepEqual(r, { status: 403, body: { error: "bad_origin" } });
  }
  assert.deepEqual([(await listWebhooks(db, workspaceId)).length, received.length], [1, 0]);
});

test("routes: the secret appears in the creation answer only, and never in the audit log", async () => {
  await pg.query("DELETE FROM workspace_webhooks");
  const audits: Audit[] = [];
  const d = settings("org:admin", audits);
  const created = await webhookCollection(request("POST", valid), d);
  assert.equal(created.status, 201);
  const { secret, webhook } = created.body as { secret: string; webhook: { id: string } };
  assert.match(secret, /^whsec_[\w-]{43}$/);
  const later = await Promise.all([webhookCollection(request("GET"), d), webhookItem(request("GET"), webhook.id, d), webhookItem(request("PATCH", { enabled: false }), webhook.id, d)]);
  assert.deepEqual(later.map((r) => r.status), [200, 200, 200]);
  assert.doesNotMatch(JSON.stringify(later), /whsec_|ciphertext/);
  assert.equal((await webhookItem(request("DELETE"), webhook.id, d)).status, 200);
  assert.deepEqual(audits.map((a) => a.action), ["webhook.created", "webhook.updated", "webhook.deleted"]);
  assert.doesNotMatch(JSON.stringify(audits), /whsec_|T0KEN/, "a URL path often holds a credential");
});

test("routes: invalid input is refused before anything is stored", async () => {
  await pg.query("DELETE FROM workspace_webhooks");
  const d = settings("org:admin");
  for (const [body, status, error] of [
    [{ ...valid, url: "http://hooks.example.com/" }, 400, "invalid_url"],
    [{ ...valid, url: "https://169.254.169.254/latest/meta-data" }, 400, "address_blocked"],
    [{ ...valid, as_identity: "alice" }, 400, "invalid_request"],
    [{ ...valid, events: [] }, 400, "invalid_request"],
    [{ ...valid, events: ["release"] }, 400, "invalid_request"],
    [{ ...valid, secret: "mine" }, 400, "invalid_request"],
    [{ ...valid, authorized_by: "user_boss" }, 400, "invalid_request"],
    [{ ...valid, repo_id: randomUUID() }, 404, "not_found"],
  ] as const) assert.deepEqual(await webhookCollection(request("POST", body), d), { status, body: { error } });
  assert.deepEqual(await listWebhooks(db, workspaceId), []);
  for (let i = 0; i < 20; i++) assert.equal((await webhookCollection(request("POST", valid), d)).status, 201);
  assert.deepEqual(await webhookCollection(request("POST", valid), d), { status: 409, body: { error: "too_many_webhooks" } });
});

test("routes: the history never contains a payload, and saving a webhook makes the caller answerable for it", async () => {
  const { webhook } = await hook("/ok", {}, "user_carol");
  await emitRepoChange(deps, workspaceId, repo, change(["app/main.ts"]));
  const d = settings("org:admin");
  const history = await webhookDeliveries(request("GET"), webhook.id, d);
  assert.equal((history.body as { deliveries: unknown[] }).deliveries.length, 1);
  assert.doesNotMatch(JSON.stringify(history), /app\/main|payload|branch/);
  const patched = await webhookItem(request("PATCH", { events: ["push"] }), webhook.id, d);
  assert.equal((patched.body as { webhook: { authorized_by: string } }).webhook.authorized_by, "user_alice");
});
