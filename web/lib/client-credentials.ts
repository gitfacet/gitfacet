// Client credentials for service accounts (OAuth 2.0 client credentials grant, RFC 6749 §4.4).
//
// A service account has a public client ID (`gfc_…`) and up to MAX_SECRETS secrets (`gfcs_…`). A
// secret is shown once and stored only as its SHA-256: it is 256 random bits, so a fast hash is
// enough. Every secret acts as the account, with the rights `.permissions` grants it; jobs that need
// different rights use different service accounts.
//
// The token endpoint exchanges a client ID and secret for a short-lived machine JWT, which the
// gateway checks like any other. Before signing anything it checks the secret, the account's
// workspace/repository binding, and that `.org/identities.yaml` at the served head still declares
// the account: removing the entry in Git revokes every secret at once.
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import type { RepoRecord } from "./store.ts";
import { fromGitHubError, identitiesAt, mayMintToken, type Caller, type Failure, type IdentityReadDeps } from "./identities-save.ts";
import type { MachineClient, MachineOwnership } from "./service-accounts.ts";

export const MAX_SECRETS = 5;
export const TOKEN_LIFETIMES = [900, 3600] as const;
export const DEFAULT_LIFETIME = 3600;
export const CLIENT_ID_RE = /^gfc_[a-f0-9]{32}$/;
const SECRET_RE = /^gfcs_[A-Za-z0-9_-]{43}$/;
const MAX_NAME = 80;

export type ClientSecretInfo = { id: string; name: string; createdBy: string; createdAt: string; lastUsedAt: string | null };

/** The client-credential rows of one repository's service accounts. */
export interface ClientSecretStore {
  clientId(machineId: string): Promise<string | null>;
  list(machineId: string): Promise<ClientSecretInfo[]>;
  /** `null`: the machine isn't bound to this repository; `"limit"`: it already has `max` secrets. */
  add(input: { machineId: string; name: string; secretHash: string; createdBy: string; max: number }): Promise<{ id: string; createdAt: string } | "limit" | null>;
  revoke(machineId: string, secretId: string): Promise<boolean>;
}

export function newSecret(): string {
  return `gfcs_${randomBytes(32).toString("base64url")}`;
}

export function hashSecret(secret: string): string {
  return createHash("sha256").update(secret, "utf8").digest("hex");
}

function sameHash(a: string, b: string): boolean {
  const x = Buffer.from(a, "hex");
  const y = Buffer.from(b, "hex");
  return x.length === y.length && x.length > 0 && timingSafeEqual(x, y);
}

// ---------------------------------------------------------------------------
// Managing secrets: the account's owner or a repository admin of the head, like minting a token.
// ---------------------------------------------------------------------------

type Allowed = { ok: true; machineId: string; me: string };

async function allowed(deps: IdentityReadDeps, ownership: MachineOwnership, caller: Caller, account: string): Promise<Allowed | Failure> {
  let out: Allowed | Failure;
  try {
    const head = await deps.loadHead();
    out = mayMintToken(head.model, await identitiesAt(deps, head.sha, head.model), caller, account);
  } catch (err) {
    return fromGitHubError(deps, err);
  }
  if (!out.ok) return out;
  // A machine declared here but bound to another tenant gets the same answer as a missing account.
  if (!(await ownership.owns(out.machineId))) return notFound(account);
  return out;
}

const notFound = (account: string): Failure => ({ ok: false, status: 404, error: "not_found", message: `No service account ${account} that you own.` });

export async function listClientSecrets(
  deps: IdentityReadDeps,
  ownership: MachineOwnership,
  secrets: ClientSecretStore,
  req: { account: string; caller: Caller },
): Promise<{ ok: true; clientId: string; secrets: ClientSecretInfo[] } | Failure> {
  const who = await allowed(deps, ownership, req.caller, req.account);
  if (!who.ok) return who;
  const clientId = await secrets.clientId(who.machineId);
  if (!clientId) return notFound(req.account);
  return { ok: true, clientId, secrets: await secrets.list(who.machineId) };
}

export async function createClientSecret(
  deps: IdentityReadDeps,
  ownership: MachineOwnership,
  secrets: ClientSecretStore,
  req: { account: string; name: unknown; caller: Caller },
): Promise<{ ok: true; clientId: string; secret: string; info: ClientSecretInfo } | Failure> {
  const name = typeof req.name === "string" ? req.name.trim() : "";
  if (!name || name.length > MAX_NAME || /[\u0000-\u001f]/.test(name))
    return { ok: false, status: 422, error: "invalid", message: `Give the secret a name of 1 to ${MAX_NAME} characters.` };
  const who = await allowed(deps, ownership, req.caller, req.account);
  if (!who.ok) return who;
  const clientId = await secrets.clientId(who.machineId);
  if (!clientId) return notFound(req.account);
  const secret = newSecret();
  const added = await secrets.add({ machineId: who.machineId, name, secretHash: hashSecret(secret), createdBy: who.me, max: MAX_SECRETS });
  if (added === null) return notFound(req.account);
  if (added === "limit")
    return { ok: false, status: 409, error: "limit", message: `${req.account} already has ${MAX_SECRETS} secrets. Revoke one first.` };
  return { ok: true, clientId, secret, info: { id: added.id, name, createdBy: who.me, createdAt: added.createdAt, lastUsedAt: null } };
}

export async function revokeClientSecret(
  deps: IdentityReadDeps,
  ownership: MachineOwnership,
  secrets: ClientSecretStore,
  req: { account: string; secretId: unknown; caller: Caller },
): Promise<{ ok: true } | Failure> {
  const who = await allowed(deps, ownership, req.caller, req.account);
  if (!who.ok) return who;
  const gone = typeof req.secretId === "string" && (await secrets.revoke(who.machineId, req.secretId));
  return gone ? { ok: true } : { ok: false, status: 404, error: "not_found", message: "No such secret." };
}

// ---------------------------------------------------------------------------
// Token endpoint
// ---------------------------------------------------------------------------

export type TokenRequest = { clientId: string; clientSecret: string; expiresIn: number };
export type OAuthError = { ok: false; status: number; error: "invalid_request" | "unsupported_grant_type" | "invalid_client" | "temporarily_unavailable" };

const INVALID_CLIENT: OAuthError = { ok: false, status: 401, error: "invalid_client" };

/** Reads an `application/x-www-form-urlencoded` token request; credentials in HTTP Basic or the body. */
export function parseTokenRequest(authorization: string | null, body: string): { ok: true; req: TokenRequest } | OAuthError {
  const form = new URLSearchParams(body);
  if (form.get("grant_type") !== "client_credentials") {
    return { ok: false, status: 400, error: form.get("grant_type") ? "unsupported_grant_type" : "invalid_request" };
  }
  let clientId = form.get("client_id");
  let clientSecret = form.get("client_secret");
  if (authorization?.toLowerCase().startsWith("basic ")) {
    // RFC 6749 §2.3.1: one method only, values form-urlencoded before base64.
    if (clientSecret !== null) return { ok: false, status: 400, error: "invalid_request" };
    const decoded = Buffer.from(authorization.slice(6).trim(), "base64").toString("utf8");
    const i = decoded.indexOf(":");
    if (i < 0) return INVALID_CLIENT;
    try {
      clientId = decodeURIComponent(decoded.slice(0, i).replace(/\+/g, " "));
      clientSecret = decodeURIComponent(decoded.slice(i + 1).replace(/\+/g, " "));
    } catch {
      return INVALID_CLIENT;
    }
  }
  if (!clientId || !clientSecret) return INVALID_CLIENT;
  const raw = form.get("expires_in");
  const expiresIn = raw === null ? DEFAULT_LIFETIME : Number(raw);
  if (!(TOKEN_LIFETIMES as readonly number[]).includes(expiresIn)) return { ok: false, status: 400, error: "invalid_request" };
  return { ok: true, req: { clientId, clientSecret, expiresIn } };
}

export type CredentialRecord = { machineId: string; repo: RepoRecord; workspaceSlug?: string; secrets: { id: string; secretHash: string }[] };

export interface ExchangeDeps {
  /** The account behind a client ID, only if its repository is enabled and its installation active. */
  lookup(clientId: string): Promise<CredentialRecord | null>;
  /** Read access to the account's repository, to check the directory at the served head. */
  repoDeps?(repo: RepoRecord): Promise<IdentityReadDeps>;
  /** Checks the declaration at the current upstream head through the Rust gateway. */
  serviceAccount?(record: CredentialRecord, machineId: string): Promise<{ declared: boolean; upstream_head: string | null }>;
  machines: Pick<MachineClient, "mintJwt">;
  touch(secretId: string): Promise<void>;
  /** Remove the account binding and all of its secrets after Git removes its directory entry. */
  revokeAccount?(record: CredentialRecord): Promise<void>;
  log?(fields: { event: string; machine_id: string; secret_id: string }): void;
}

export async function exchangeClientCredentials(
  deps: ExchangeDeps,
  req: TokenRequest,
): Promise<{ ok: true; accessToken: string; expiresIn: number } | OAuthError> {
  // Same answer for every refusal, and no token signed before all checks pass.
  if (!CLIENT_ID_RE.test(req.clientId) || !SECRET_RE.test(req.clientSecret)) return INVALID_CLIENT;
  const record = await deps.lookup(req.clientId);
  if (!record) return INVALID_CLIENT;
  const hash = hashSecret(req.clientSecret);
  let match: string | null = null;
  for (const s of record.secrets) if (sameHash(s.secretHash, hash)) match = s.id;
  if (!match) return INVALID_CLIENT;

  try {
    const declared = deps.serviceAccount
      ? (await deps.serviceAccount(record, record.machineId)).declared
      : await (async () => {
        if (!deps.repoDeps) throw new Error("service account gateway is not configured");
        const repo = await deps.repoDeps(record.repo);
        const head = await repo.loadHead();
        return (await identitiesAt(repo, head.sha, head.model)).some((i) => i.type === "service" && i.sub === record.machineId);
      })();
    if (!declared) {
      try {
        await deps.revokeAccount?.(record);
      } catch (err) {
        console.error("client credentials: removed account purge failed:", (err as Error).message);
        return { ok: false, status: 503, error: "temporarily_unavailable" };
      }
      return INVALID_CLIENT;
    }
  } catch (err) {
    console.error("client credentials: directory check:", (err as Error).message);
    return { ok: false, status: 503, error: "temporarily_unavailable" };
  }

  const { token } = await deps.machines.mintJwt(record.machineId, req.expiresIn, match);
  (deps.log ?? ((fields) => console.info(JSON.stringify(fields))))({ event: "oauth_token_exchange", machine_id: record.machineId, secret_id: match });
  await deps.touch(match).catch((err) => console.error("client credentials: last use not saved:", (err as Error).message));
  return { ok: true, accessToken: token, expiresIn: req.expiresIn };
}
