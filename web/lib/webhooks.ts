// Outbound webhooks (ADR-032), pure logic: destination checks, signature, secret envelope, event
// payloads and the read-rights gate. Database and network live in lib/server/webhooks.ts.
import { createCipheriv, createDecipheriv, createHmac, hkdfSync, randomBytes, timingSafeEqual } from "node:crypto";
import { BlockList, isIP } from "node:net";
import { z } from "zod";
import { dirChain, isService, resolve, type RepoModel } from "./acl.ts";

export const WEBHOOK_EVENTS = ["push", "branch", "pull_request", "ci_run", "permissions"] as const;
export type WebhookEventName = (typeof WEBHOOK_EVENTS)[number];

export const WEBHOOK_TIMEOUT_MS = 5_000;
export const MAX_WEBHOOKS_PER_WORKSPACE = 20;
export const MAX_DELIVERIES_PER_WEBHOOK = 100;

// ---------------------------------------------------------------------------
// Destination (SSRF).
// ---------------------------------------------------------------------------

export type WebhookFailure =
  | "invalid_url"
  | "address_blocked"
  | "dns_failed"
  | "timeout"
  | "redirect_refused"
  | "http_error"
  | "connection_failed"
  | "secret_unavailable";

/** The message is a fixed code: it is stored and shown, so it never carries an address or a response. */
export class WebhookError extends Error {
  readonly code: WebhookFailure;
  constructor(code: WebhookFailure) {
    super(code);
    this.name = "WebhookError";
    this.code = code;
  }
}

/** `allowInsecureLocal` opens http and loopback addresses. Tests only: no route or setting sets it. */
export type DestinationOptions = { allowInsecureLocal?: boolean };

const blocked4 = new BlockList();
for (const cidr of [
  "0.0.0.0/8", // unspecified, "this network"
  "10.0.0.0/8", // RFC 1918
  "100.64.0.0/10", // carrier-grade NAT
  "127.0.0.0/8", // loopback
  "169.254.0.0/16", // link-local, cloud metadata
  "172.16.0.0/12", // RFC 1918
  "192.0.0.0/24", // protocol assignments
  "192.0.2.0/24", // documentation
  "192.88.99.0/24", // 6to4 relays
  "192.168.0.0/16", // RFC 1918
  "198.18.0.0/15", // benchmarking
  "198.51.100.0/24", // documentation
  "203.0.113.0/24", // documentation
  "224.0.0.0/4", // multicast
  "240.0.0.0/4", // reserved, broadcast
]) {
  const [address, bits] = cidr.split("/");
  blocked4.addSubnet(address, Number(bits), "ipv4");
}

// IPv6 is an allowlist: only global unicast. Loopback, unspecified, link-local, unique-local,
// multicast, NAT64 and IPv4-mapped addresses are all outside 2000::/3.
const global6 = new BlockList();
global6.addSubnet("2000::", 3, "ipv6");
const blocked6 = new BlockList();
for (const [address, bits] of [
  ["2001::", 23], // protocol assignments, Teredo
  ["2001:db8::", 32], // documentation
  ["2002::", 16], // 6to4: embeds an IPv4 address
  ["3fff::", 20], // documentation
] as const) blocked6.addSubnet(address, bits, "ipv6");

/** Whether a webhook may connect to this IP address. Anything unparsable is refused. */
export function isPublicAddress(address: string): boolean {
  const family = isIP(address);
  if (family === 4) return !blocked4.check(address, "ipv4");
  // BlockList matches an IPv4-mapped address against IPv4 rules, hence the explicit check first.
  if (family === 6) return !/^::ffff:/i.test(address) && !address.includes("%") && global6.check(address, "ipv6") && !blocked6.check(address, "ipv6");
  return false;
}

const isLoopback = (address: string) => address === "::1" || (isIP(address) === 4 && address.startsWith("127."));
const allowed = (address: string, options: DestinationOptions) => isPublicAddress(address) || (options.allowInsecureLocal === true && isLoopback(address));

/** Host of a URL as an IP literal or DNS name, without the IPv6 brackets. */
const hostOf = (url: URL) => url.hostname.replace(/^\[|\]$/g, "");

/**
 * Checks everything that can be known before DNS. The WHATWG parser has already turned
 * `0x7f.1` or `2130706433` into dotted form, so literal checks see the real address.
 */
export function parseWebhookUrl(raw: string, options: DestinationOptions = {}): URL {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new WebhookError("invalid_url");
  }
  if (raw.length > 2048 || url.hash) throw new WebhookError("invalid_url");
  if (url.protocol !== "https:" && !(options.allowInsecureLocal && url.protocol === "http:")) throw new WebhookError("invalid_url");
  if (url.username || url.password) throw new WebhookError("invalid_url");
  const host = hostOf(url).toLowerCase().replace(/\.+$/, "");
  if (!host) throw new WebhookError("invalid_url");
  if (isIP(host)) {
    if (!allowed(host, options)) throw new WebhookError("address_blocked");
  } else if (!options.allowInsecureLocal && (!host.includes(".") || /(^|\.)(localhost|local|internal)$/.test(host))) {
    throw new WebhookError("address_blocked");
  }
  return url;
}

export type ResolvedAddress = { address: string; family: number };
export type Resolver = (host: string) => Promise<ResolvedAddress[]>;

/**
 * Resolves the host once and returns the address to connect to. One private answer among public
 * ones refuses the whole host. The caller must connect to the returned address, never to the name:
 * a second lookup could answer differently (DNS rebinding).
 */
export async function resolveDestination(url: URL, lookup: Resolver, options: DestinationOptions = {}): Promise<ResolvedAddress> {
  const host = hostOf(url);
  const literal = isIP(host);
  let addresses: ResolvedAddress[];
  try {
    addresses = literal ? [{ address: host, family: literal }] : await lookup(host);
  } catch {
    throw new WebhookError("dns_failed");
  }
  if (!addresses.length) throw new WebhookError("dns_failed");
  if (!addresses.every((a) => allowed(a.address, options))) throw new WebhookError("address_blocked");
  return addresses[0];
}

// ---------------------------------------------------------------------------
// Signature.
// ---------------------------------------------------------------------------

/** `sha256=` and the HMAC-SHA256 of `<timestamp>.<body>`: signing the timestamp stops replays. */
export function signWebhook(secret: string, timestamp: number, body: string): string {
  return `sha256=${createHmac("sha256", secret).update(`${timestamp}.${body}`).digest("hex")}`;
}

/** What a receiver does. Kept here as the reference for the docs and the tests. */
export function verifyWebhook(secret: string, headers: Headers, body: string, nowSeconds: number, toleranceSeconds = 300): boolean {
  const timestamp = Number(headers.get("x-gitfacet-timestamp"));
  if (!Number.isInteger(timestamp) || Math.abs(nowSeconds - timestamp) > toleranceSeconds) return false;
  const expected = Buffer.from(signWebhook(secret, timestamp, body));
  const actual = Buffer.from(headers.get("x-gitfacet-signature-256") ?? "");
  return expected.length === actual.length && timingSafeEqual(expected, actual);
}

export function webhookHeaders(input: { secret: string; event: string; deliveryId: string; timestamp: number; body: string }): Record<string, string> {
  return {
    "Content-Type": "application/json",
    "User-Agent": "GitFacet-Webhook/1",
    "X-GitFacet-Event": input.event,
    "X-GitFacet-Delivery": input.deliveryId,
    "X-GitFacet-Timestamp": String(input.timestamp),
    "X-GitFacet-Signature-256": signWebhook(input.secret, input.timestamp, input.body),
  };
}

// ---------------------------------------------------------------------------
// Signing secret, encrypted at rest.
// ---------------------------------------------------------------------------

export const newWebhookSecret = () => `whsec_${randomBytes(32).toString("base64url")}`;

/** AES key derived from WEBHOOK_SECRET_KEY, else BETTER_AUTH_SECRET. */
export function webhookKey(env: { WEBHOOK_SECRET_KEY?: string; BETTER_AUTH_SECRET?: string }): Buffer {
  const master = env.WEBHOOK_SECRET_KEY || env.BETTER_AUTH_SECRET;
  if (!master || master.length < 32) throw new WebhookError("secret_unavailable");
  return Buffer.from(hkdfSync("sha256", master, "", "gitfacet/webhook-secret/v1", 32));
}

/** `v1.<iv>.<tag>.<ciphertext>`. The webhook id is authenticated: a row's envelope is useless in another row. */
export function encryptWebhookSecret(key: Buffer, webhookId: string, secret: string): string {
  const iv = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", key, iv, { authTagLength: 16 });
  cipher.setAAD(Buffer.from(webhookId));
  const ciphertext = Buffer.concat([cipher.update(secret, "utf8"), cipher.final()]);
  return ["v1", iv.toString("base64url"), cipher.getAuthTag().toString("base64url"), ciphertext.toString("base64url")].join(".");
}

export function decryptWebhookSecret(key: Buffer, webhookId: string, envelope: string): string {
  try {
    const [version, iv, tag, ciphertext, extra] = envelope.split(".");
    if (version !== "v1" || extra !== undefined) throw new Error("envelope");
    const decipher = createDecipheriv("aes-256-gcm", key, Buffer.from(iv, "base64url"), { authTagLength: 16 });
    decipher.setAAD(Buffer.from(webhookId));
    decipher.setAuthTag(Buffer.from(tag, "base64url"));
    return Buffer.concat([decipher.update(Buffer.from(ciphertext, "base64url")), decipher.final()]).toString("utf8");
  } catch {
    throw new WebhookError("secret_unavailable");
  }
}

// ---------------------------------------------------------------------------
// Events. Strict schemas: a field that is not listed here cannot leave the server.
// ---------------------------------------------------------------------------

const path = z.string().min(1).max(4096);
const paths = z.array(path).min(1).max(4096);
const branch = z.string().min(1).max(1024);

export const webhookDataSchema = z.discriminatedUnion("event", [
  z.strictObject({ event: z.literal("push"), branch, paths }),
  z.strictObject({ event: z.literal("branch"), branch, paths }),
  z.strictObject({ event: z.literal("permissions"), branch, paths }),
  z.strictObject({ event: z.literal("pull_request"), action: z.enum(["opened", "approved"]), number: z.number().int().positive(), branch, paths }),
  z.strictObject({
    event: z.literal("ci_run"),
    job_id: z.string().max(64),
    job_name: z.string().max(256),
    conclusion: z.enum(["success", "failure", "cancelled", "timed_out"]),
    branch,
    // Workflow folder first, then every folder the job's log may quote. "" is the repository root.
    folders: z.array(z.string().max(4096)).min(1).max(4096),
  }),
]);
export type WebhookData = z.infer<typeof webhookDataSchema>;

export type WebhookPayload = {
  event: WebhookEventName | "ping";
  created_at: string;
  workspace: { id: string };
  repository?: { id: string; name: string };
  data?: Omit<WebhookData, "event">;
};

export function buildPayload(input: { workspaceId: string; repo: { id: string; name: string }; data: WebhookData; now?: Date }): WebhookPayload {
  const { event, ...data } = webhookDataSchema.parse(input.data);
  return {
    event,
    created_at: (input.now ?? new Date()).toISOString(),
    workspace: { id: input.workspaceId },
    repository: { id: input.repo.id, name: input.repo.name },
    data,
  };
}

export const pingPayload = (workspaceId: string, now = new Date()): WebhookPayload => ({
  event: "ping",
  created_at: now.toISOString(),
  workspace: { id: workspaceId },
});

/** The event data of a stored payload, to check it again before a redelivery. `null`: not an event we built. */
export function payloadData(payload: WebhookPayload): WebhookData | null {
  const parsed = webhookDataSchema.safeParse({ ...payload.data, event: payload.event });
  return parsed.success ? parsed.data : null;
}

const isPermissionFile = (p: string) => p === ".permissions" || p.endsWith("/.permissions");
const isGovernanceFile = (p: string) => isPermissionFile(p) || p.startsWith(".org/");

export type RepoChange = {
  trigger: "push:main" | "push:branch" | "pull_request";
  branch: string;
  paths: string[];
  headSha: string;
  prNumber?: number;
  approval?: boolean;
};

/** Events announced for one change reported by the gateway. */
export function eventsForChange(change: RepoChange): WebhookData[] {
  const base = { branch: change.branch, paths: change.paths };
  if (change.trigger === "push:branch") return [{ event: "branch", ...base }];
  if (change.trigger === "pull_request") {
    return change.prNumber ? [{ event: "pull_request", action: change.approval ? "approved" : "opened", number: change.prNumber, ...base }] : [];
  }
  const rules = change.paths.filter(isPermissionFile);
  return [{ event: "push", ...base }, ...(rules.length ? [{ event: "permissions" as const, branch: change.branch, paths: rules }] : [])];
}

// ---------------------------------------------------------------------------
// Read-rights gate.
// ---------------------------------------------------------------------------

/** Rules at the tip of the default branch. */
export type AclSnapshot = { sha: string; model: RepoModel };

/** Everything an event touched. `headSha` is the default-branch commit it produced, when known. */
export type EventScope = { event: WebhookEventName; paths: string[]; folders?: string[]; headSha?: string };

/**
 * Whether an event may be announced to `service` on behalf of `person`: both must be able to read
 * every path it touched, under the default branch's rules. Any doubt answers no.
 */
export function mayAnnounce(acl: AclSnapshot | null, who: { service: string; person: string | null }, scope: EventScope): boolean {
  if (!acl || !who.person) return false;
  const { model, sha } = acl;
  // `@all` matches any non-empty name, so an undeclared agent must be refused explicitly.
  if (!who.service.startsWith("agent-") || !isService(model.org, who.service)) return false;
  const targets = [
    ...scope.paths.map((p) => ({ path: p, type: "file" as const })),
    ...(scope.folders ?? []).map((p) => ({ path: p, type: "dir" as const })),
  ];
  if (!targets.length) return false;

  const existing = new Set(model.entries.map((e) => `${e.type}:${e.path}`));
  // A path deleted from the default branch may have been hidden by a rule deleted with it. Today's
  // rules only speak for it when no rule moved in that push and nothing was pushed since.
  const main = scope.event === "push" || scope.event === "permissions" || scope.event === "ci_run";
  const rulesUnchanged = scope.headSha === sha && !scope.paths.some(isGovernanceFile);

  return targets.every(({ path: p, type }) => {
    if (main && !rulesUnchanged && !existing.has(`${type}:${p}`)) return false;
    // A malformed file may have lost an `inherit: false`.
    if (dirChain(p, type).some((dir) => model.perms[dir]?.errors.length)) return false;
    return [who.service, who.person as string].every((name) => resolve(model, name, p, type).role !== "none");
  });
}
