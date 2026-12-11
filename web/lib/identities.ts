// Directory of identities (`.org/identities.yaml`): the people and service accounts a repository
// knows, edited from the team settings. Pure: reading, validating and rewriting the YAML, with the
// same rules as the gateway (server/crates/acl/src/parse.rs), so an edit the gateway would refuse
// is refused here first. Comments and order in the file are kept.
import { isMap, isScalar, parseDocument, type Document, type YAMLMap } from "yaml";
import type { RepoModel } from "./acl.ts";

export const IDENTITIES_PATH = ".org/identities.yaml";
/** Legacy location, still read; the first edit from the app moves it to IDENTITIES_PATH. */
export const USERS_PATH = ".org/users.yaml";
export const IDENTITIES_VERSION = 3;
export const SERVICE_PREFIX = "agent-";
/** Clerk machine ids, the `sub` of a service account's tokens. */
export const MACHINE_PREFIX = "mch_";

export type IdentityType = "user" | "service";

export interface Identity {
  name: string;
  type: IdentityType;
  admin: boolean;
  iss?: string;
  sub?: string;
  email?: string;
  owner?: string;
}

export const NAME_RE = /^[a-z0-9][a-z0-9._-]*$/;
const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
export const MAX_NAME = 64;

export const isDirectoryPath = (p: string) => p === IDENTITIES_PATH || p === USERS_PATH;

/** Entries of the directory, current (`identities:`) or legacy (`users:`) format. */
export function parseIdentities(text: string): Identity[] {
  const js = parseDocument(text).toJS() as Record<string, unknown> | null;
  const map = (js?.identities ?? js?.users) as Record<string, Record<string, unknown> | null> | undefined;
  if (!map || typeof map !== "object") return [];
  const str = (v: unknown) => (typeof v === "string" && v.trim() ? v.trim() : undefined);
  return Object.entries(map).map(([name, e]) => ({
    name,
    type: e?.type === "service" ? "service" : "user",
    admin: e?.admin === true,
    iss: str(e?.iss),
    sub: str(e?.sub),
    email: str(e?.email)?.toLowerCase(),
    owner: str(e?.owner),
  }));
}

export class IdentityError extends Error {
  code: "invalid" | "exists" | "not_found" | "in_use" | "last_admin" | "no_directory";
  constructor(code: IdentityError["code"], message: string) {
    super(message);
    this.name = "IdentityError";
    this.code = code;
  }
}

/** What the browser may ask for. The service account's `sub` is never taken from the browser. */
export type IdentityRequest =
  | { action: "add_user"; name: string; email: string; admin: boolean }
  | { action: "add_service"; name: string; owner?: string }
  | { action: "remove"; name: string };

/** A change to apply: a request, with the machine identity filled in by the server. */
export type IdentityChange =
  | Extract<IdentityRequest, { action: "add_user" | "remove" }>
  | { action: "add_service"; name: string; owner?: string; sub: string; iss?: string };

export function parseRequest(body: unknown): IdentityRequest {
  const b = (body ?? {}) as Record<string, unknown>;
  const name = typeof b.name === "string" ? b.name.trim().toLowerCase() : "";
  if (!name || name.length > MAX_NAME) throw new IdentityError("invalid", "Enter a name.");
  switch (b.action) {
    case "add_user": {
      const email = typeof b.email === "string" ? b.email.trim().toLowerCase() : "";
      return { action: "add_user", name, email, admin: b.admin === true };
    }
    case "add_service": {
      const owner = typeof b.owner === "string" ? b.owner.trim() : "";
      return owner ? { action: "add_service", name, owner } : { action: "add_service", name };
    }
    case "remove":
      return { action: "remove", name };
    default:
      throw new IdentityError("invalid", "Unknown action.");
  }
}

/** Where `name` is still used: grants, group memberships, ownership of a service account. */
export function usesOf(model: RepoModel, identities: Identity[], name: string): string[] {
  const out: string[] = [];
  for (const p of Object.values(model.perms)) {
    for (const scope of [p.folder, ...Object.values(p.files)]) {
      if (scope.grants.some((g) => g.principal === name)) {
        out.push(p.path);
        break;
      }
    }
  }
  for (const [g, members] of Object.entries(model.org.groups)) if (members.includes(name)) out.push(`.org/groups/${g}.yaml`);
  for (const i of identities) if (i.owner === name) out.push(`owner of ${i.name}`);
  return out;
}

export type DirectoryFile = { path: string; text: string };
export type IdentityEdit = { files: { path: string; text: string | null }[]; message: string };

/**
 * Applies `change` to the directory as it is at the head (`dir`, `null` if the repository has none),
 * checking it against the rules of that same head. Moves a legacy `.org/users.yaml` to
 * `.org/identities.yaml` in the same commit.
 */
export function applyChange(dir: DirectoryFile | null, model: RepoModel, change: IdentityChange): IdentityEdit {
  if (!dir) throw new IdentityError("no_directory", `This repository has no ${IDENTITIES_PATH}: add one with at least one super-admin first.`);
  const doc = parseDocument(dir.text);
  if (doc.errors.length) throw new IdentityError("invalid", `${dir.path} can't be read: ${doc.errors[0].message}`);
  const migrated = dir.path === USERS_PATH;
  const entries = migrated ? toIdentities(doc) : entriesOf(doc, "identities");
  const current = parseIdentities(dir.text);
  const byName = new Map(current.map((i) => [i.name, i]));

  let message: string;
  switch (change.action) {
    case "add_user": {
      checkNewName(change.name, byName);
      if (change.name.startsWith(SERVICE_PREFIX)) throw new IdentityError("invalid", `Names starting with ${SERVICE_PREFIX} are for service accounts.`);
      if (!EMAIL_RE.test(change.email) || change.email.length > 254) throw new IdentityError("invalid", "Enter a valid email address.");
      const taken = current.find((i) => i.email === change.email);
      if (taken) throw new IdentityError("exists", `${change.email} is already used by ${taken.name}.`);
      entries.set(change.name, doc.createNode(change.admin ? { admin: true, email: change.email } : { email: change.email }));
      message = `chore(org): add ${change.name} to ${IDENTITIES_PATH}${change.admin ? " as super-admin" : ""}`;
      break;
    }
    case "add_service": {
      checkNewName(change.name, byName);
      if (!change.name.startsWith(SERVICE_PREFIX) || change.name.length === SERVICE_PREFIX.length)
        throw new IdentityError("invalid", `A service account's name starts with ${SERVICE_PREFIX}, for example ${SERVICE_PREFIX}ci.`);
      // The owner is optional; when named, it is a person of the directory.
      if (change.owner !== undefined) {
        const owner = byName.get(change.owner);
        if (!owner || owner.type !== "user") throw new IdentityError("invalid", `The owner must be a person of the directory.`);
      }
      if (!change.sub.startsWith(MACHINE_PREFIX)) throw new IdentityError("invalid", "Unexpected machine identity.");
      if (current.some((i) => i.sub === change.sub)) throw new IdentityError("exists", "This machine is already in the directory.");
      const node: Record<string, string> = { type: "service" };
      if (change.owner) node.owner = change.owner;
      if (change.iss) node.iss = change.iss;
      node.sub = change.sub;
      entries.set(change.name, doc.createNode(node));
      message = `chore(org): add service account ${change.name}${change.owner ? ` (owner: ${change.owner})` : ""}`;
      break;
    }
    case "remove": {
      const target = byName.get(change.name);
      if (!target) throw new IdentityError("not_found", `${change.name} isn't in the directory.`);
      if (target.type === "user" && target.admin && current.filter((i) => i.type === "user" && i.admin).length === 1)
        throw new IdentityError("last_admin", `${change.name} is the last super-admin: make someone else super-admin first.`);
      const uses = usesOf(model, current, change.name);
      if (uses.length) throw new IdentityError("in_use", `${change.name} is still used in ${uses.slice(0, 3).join(", ")}${uses.length > 3 ? "…" : ""}. Remove those first.`);
      entries.delete(change.name);
      message = `chore(org): remove ${target.type === "service" ? "service account " : ""}${change.name} from ${IDENTITIES_PATH}`;
      break;
    }
  }
  if (migrated) message += `\n\nRename ${USERS_PATH} to ${IDENTITIES_PATH} (format version ${IDENTITIES_VERSION}).`;
  const files: IdentityEdit["files"] = [{ path: IDENTITIES_PATH, text: doc.toString() }];
  if (migrated) files.push({ path: USERS_PATH, text: null });
  return { files, message };
}

function checkNewName(name: string, byName: Map<string, Identity>) {
  if (!NAME_RE.test(name) || name.length > MAX_NAME)
    throw new IdentityError("invalid", "Names use lowercase letters, digits, dots, dashes and underscores, and start with a letter or digit.");
  if (byName.has(name)) throw new IdentityError("exists", `${name} is already in the directory.`);
}

function entriesOf(doc: Document, key: string): YAMLMap {
  const root = doc.contents;
  if (!isMap(root)) throw new IdentityError("invalid", "The directory must be a YAML map.");
  let node = root.get(key, true);
  if (node == null || (isScalar(node) && node.value == null)) {
    root.set(key, doc.createNode({}));
    node = root.get(key, true);
  }
  if (!isMap(node)) throw new IdentityError("invalid", `${key} must be a map of name → entry.`);
  return node as YAMLMap;
}

/** Legacy `version: 2` / `users:` → `version: 3` / `identities:`, in place (comments kept). */
function toIdentities(doc: Document): YAMLMap {
  const root = doc.contents;
  if (!isMap(root)) throw new IdentityError("invalid", "The directory must be a YAML map.");
  root.set("version", IDENTITIES_VERSION);
  const pair = root.items.find((p) => isScalar(p.key) && p.key.value === "users");
  if (pair && isScalar(pair.key)) pair.key.value = "identities";
  return entriesOf(doc, "identities");
}
