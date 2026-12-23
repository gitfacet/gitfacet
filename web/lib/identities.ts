// Directory of identities (`.org/identities.yaml`): the people and service accounts a repository
// knows, edited from its own page in the reader. Pure: reading, validating and rewriting the YAML, with the
// same rules as the gateway (server/crates/acl/src/parse.rs), so an edit the gateway would refuse
// is refused here first. Comments and order in the file are kept.
import { isMap, isScalar, parseDocument, type Document, type YAMLMap } from "yaml";

export const IDENTITIES_PATH = ".org/identities.yaml";
/** Legacy location, still read; the first edit from the app moves it to IDENTITIES_PATH. */
export const USERS_PATH = ".org/users.yaml";
export const IDENTITIES_VERSION = 3;
export const SERVICE_PREFIX = "agent-";
/** Machine ids, the `sub` of a service account's tokens. */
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
/** Name given when nothing usable is left of an email's local part (same as the gateway). */
export const FALLBACK_NAME = "member";

/**
 * Readable name derived from an email: the same rule as the gateway (`person_id_from_email_local`
 * in server/crates/core/src/types.rs), checked on both sides against
 * server/crates/core/src/person_id_vectors.json. The local part (before the first `@`, lowercased)
 * has every run of characters outside `[a-z0-9._-]` replaced by `-` (`alice+qa` → `alice-qa`),
 * leading `.`, `_` and `-` dropped, and is cut to 64 characters; `fallback` when nothing is left or
 * when it would start with `agent-`. A valid name is kept as is.
 *
 * Not unique (`a+b` and `a-b` give the same name): a starting point for a directory name, never a
 * key. Rights follow the directory entry bound to the account's (`iss`, `sub`) or exact email.
 */
export function personIdFromEmail(email: string | null | undefined, fallback = FALLBACK_NAME): string {
  const local = (email ?? "").trim().toLowerCase().split("@")[0];
  const name = local.replace(/[^a-z0-9._-]+/g, "-").replace(/^[._-]+/, "").slice(0, MAX_NAME);
  return !name || name.startsWith(SERVICE_PREFIX) ? fallback : name;
}
const USER_ID_RE = /^user_[A-Za-z0-9]{1,64}$/;

function normalizeIssuer(issuer: string | undefined): string | undefined {
  const normalized = issuer?.trim().replace(/\/+$/, "");
  return normalized || undefined;
}

function issuersMayOverlap(a: string | undefined, b: string | undefined): boolean {
  const na = normalizeIssuer(a);
  const nb = normalizeIssuer(b);
  return !na || !nb || na === nb;
}

/** Short address of the directory's page in the reader, whichever file the repository uses. */
export const DIRECTORY_ALIAS = ".org/identities";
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
    /** Legacy `admin: true` flag: grants nothing, repository admins come from the root `.permissions`. */
    admin: e?.admin === true,
    iss: str(e?.iss),
    sub: str(e?.sub),
    email: str(e?.email)?.toLowerCase(),
    owner: str(e?.owner),
  }));
}

export class IdentityError extends Error {
  code: "invalid" | "exists" | "not_found" | "changed" | "last_admin" | "no_directory";
  constructor(code: IdentityError["code"], message: string) {
    super(message);
    this.name = "IdentityError";
    this.code = code;
  }
}

/**
 * What the browser may ask for. The service account's `sub` is never taken from the browser, and a
 * member's `userId` is only looked up among the workspace's members.
 */
export type IdentityRequest =
  | { action: "add_user"; name: string; email: string; access: RootAccess; account?: Account }
  | { action: "add_member"; name: string; userId: string; access: RootAccess }
  /** Binds an entry already there, not linked to any account yet, to a member's account. */
  | { action: "link_member"; name: string; userId: string }
  | { action: "add_service"; name: string; owner?: string }
  /** Several invited people in one commit, all with the same `access`. */
  | { action: "add_users"; people: { name: string; email: string; account?: Account }[]; access: RootAccess }
  /** `digest` is the one of the preview the person reviewed (lib/identity-removal.ts). */
  | { action: "remove"; name: string; digest: string };

/**
 * What a person added to the directory gets on the root folder, as a grant in the root `.permissions`
 * (lib/identities-save.ts): "none" adds no grant, "admin" makes them a repository admin (ADR-019).
 */
export type RootAccess = "none" | "read" | "write" | "admin";
export const ROOT_ACCESS: RootAccess[] = ["none", "read", "write", "admin"];

/** `access` from a request; a legacy `admin: true` means "admin". */
function accessOf(b: Record<string, unknown>): RootAccess {
  if (b.access === undefined) return b.admin === true ? "admin" : "none";
  if (typeof b.access !== "string" || !ROOT_ACCESS.includes(b.access as RootAccess)) throw new IdentityError("invalid", "Unknown access level.");
  return b.access as RootAccess;
}

/** " with edit access to the root folder", for a commit message. */
export function accessNote(access: RootAccess, many = false): string {
  if (access === "admin") return many ? " as repository admins" : " as repository admin";
  if (access === "write") return " with edit access to the root folder";
  if (access === "read") return " with view access to the root folder";
  return "";
}

/**
 * The GitFacet account an email belongs to, looked up by the server (lib/people.ts `bindAccounts`), never
 * taken from a request: written as `sub` instead of the email.
 */
export type Account = { sub: string; iss?: string };

/** A change to apply: a request, with the account or machine identity filled in by the server. */
export type IdentityChange =
  | Extract<IdentityRequest, { action: "add_user" | "add_users" }>
  | { action: "remove"; name: string }
  /** `email` is only compared with the entries already there, never written. */
  | { action: "add_member"; name: string; access: RootAccess; sub: string; iss?: string; email?: string }
  | { action: "link_member"; name: string; sub: string; iss?: string; email?: string }
  | { action: "add_service"; name: string; owner?: string; sub: string; iss?: string };

/** Changes that only touch the directory; a removal also clears rules (lib/identity-removal.ts). */
export type DirectoryChange = Exclude<IdentityChange, { action: "remove" }>;

const MAX_PEOPLE = 50;

/** `preview`: the changes are about to be reviewed, so a removal has no digest yet. */
export function parseRequest(body: unknown, preview = false): IdentityRequest {
  const b = (body ?? {}) as Record<string, unknown>;
  if (b.action === "add_users") {
    if (!Array.isArray(b.people) || b.people.length === 0 || b.people.length > MAX_PEOPLE) throw new IdentityError("invalid", `Add between 1 and ${MAX_PEOPLE} people.`);
    return {
      action: "add_users",
      people: b.people.map((p) => {
        const one = parseRequest({ ...(p as object), action: "add_user" }) as Extract<IdentityRequest, { action: "add_user" }>;
        return { name: one.name, email: one.email };
      }),
      access: accessOf(b),
    };
  }
  const name = typeof b.name === "string" ? b.name.trim().toLowerCase() : "";
  if (!name || name.length > MAX_NAME) throw new IdentityError("invalid", "Enter a name.");
  switch (b.action) {
    case "add_user": {
      const email = typeof b.email === "string" ? b.email.trim().toLowerCase() : "";
      return { action: "add_user", name, email, access: accessOf(b) };
    }
    case "add_member": {
      const userId = typeof b.userId === "string" ? b.userId : "";
      if (!USER_ID_RE.test(userId)) throw new IdentityError("invalid", "Unknown member.");
      return { action: "add_member", name, userId, access: accessOf(b) };
    }
    case "link_member": {
      const userId = typeof b.userId === "string" ? b.userId : "";
      if (!USER_ID_RE.test(userId)) throw new IdentityError("invalid", "Unknown member.");
      return { action: "link_member", name, userId };
    }
    case "add_service": {
      const owner = typeof b.owner === "string" ? b.owner.trim() : "";
      return owner ? { action: "add_service", name, owner } : { action: "add_service", name };
    }
    case "remove":
      if (preview) return { action: "remove", name, digest: "" };
      if (typeof b.digest !== "string" || !/^[0-9a-f]{64}$/.test(b.digest)) throw new IdentityError("invalid", "Review the changes before removing.");
      return { action: "remove", name, digest: b.digest };
    default:
      throw new IdentityError("invalid", "Unknown action.");
  }
}

export type DirectoryFile = { path: string; text: string };
export type IdentityEdit = { files: { path: string; text: string | null }[]; message: string };

/**
 * Applies `change` to the directory as it is at the head (`dir`, `null` if the repository has none).
 * Moves a legacy `.org/users.yaml` to
 * `.org/identities.yaml` in the same commit. A removal here is only the directory's part: the rules
 * naming the person are cleared by planRemoval (lib/identity-removal.ts), which every removal uses.
 */
export function applyChange(dir: DirectoryFile | null, change: IdentityChange): IdentityEdit {
  if (!dir) throw new IdentityError("no_directory", `This repository has no ${IDENTITIES_PATH}: add one with at least one repository admin first.`);
  if (change.action === "add_users") {
    const [first, ...others] = change.people;
    const edit = applyChange(dir, { action: "add_user", ...first, access: change.access });
    for (const person of others)
      edit.files[0] = applyChange({ path: IDENTITIES_PATH, text: edit.files[0].text! }, { action: "add_user", ...person, access: change.access }).files[0];
    const details = edit.message.split("\n\n").slice(1); // the rename of a legacy directory
    if (others.length)
      edit.message = [
        `chore(org): add ${change.people.length} people to ${IDENTITIES_PATH}${accessNote(change.access, true)}`,
        change.people.map((p) => `- ${p.name}`).join("\n"),
        ...details,
      ].join("\n\n");
    return edit;
  }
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
      const { account } = change;
      if (account && current.some((i) => i.sub === account.sub && issuersMayOverlap(i.iss, account.iss)))
        throw new IdentityError("exists", `${change.email} is already in the directory under another name.`);
      // Admin or not is said by the root .permissions (lib/identities-save.ts), never here.
      entries.set(change.name, doc.createNode(account ? { ...(account.iss ? { iss: account.iss } : {}), sub: account.sub } : { email: change.email }));
      message = `chore(org): add ${change.name} to ${IDENTITIES_PATH}${accessNote(change.access)}`;
      break;
    }
    case "add_member": {
      checkNewName(change.name, byName);
      if (change.name.startsWith(SERVICE_PREFIX)) throw new IdentityError("invalid", `Names starting with ${SERVICE_PREFIX} are for service accounts.`);
      const taken = current.find(
        (i) =>
          i.type === "user" &&
          issuersMayOverlap(i.iss, change.iss) &&
          (i.sub ? i.sub === change.sub : !!change.email && i.email === change.email),
      );
      if (taken) throw new IdentityError("exists", `This person is already in the directory as ${taken.name}.`);
      entries.set(change.name, doc.createNode({ ...(change.iss ? { iss: change.iss } : {}), sub: change.sub }));
      message = `chore(org): add ${change.name} to ${IDENTITIES_PATH}${accessNote(change.access)}`;
      break;
    }
    case "link_member": {
      const target = byName.get(change.name);
      if (!target || target.type !== "user") throw new IdentityError("not_found", `${change.name} isn't a person of the directory.`);
      // Never moves a name, and the rights that come with it, from one account to another.
      if (target.sub) throw new IdentityError("exists", `${change.name} is already linked to an account.`);
      const taken = current.find(
        (i) =>
          i.name !== change.name &&
          i.type === "user" &&
          issuersMayOverlap(i.iss, change.iss) &&
          (i.sub ? i.sub === change.sub : !!change.email && i.email === change.email),
      );
      if (taken) throw new IdentityError("exists", `This person is already in the directory as ${taken.name}.`);
      const entry = entries.get(change.name, true);
      if (isMap(entry)) {
        entry.delete("email");
        if (change.iss) entry.set("iss", change.iss);
        else entry.delete("iss");
        entry.set("sub", change.sub);
      } else entries.set(change.name, doc.createNode({ ...(change.iss ? { iss: change.iss } : {}), sub: change.sub }));
      message = `chore(org): link ${change.name} to their GitFacet account`;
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
      for (const item of entries.items) if (isMap(item.value) && item.value.get("owner") === change.name) item.value.delete("owner");
      keepComment(entries, change.name);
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

/** A comment above an entry being removed moves to the next one, unless it is about that entry. */
function keepComment(entries: YAMLMap, name: string) {
  const i = entries.items.findIndex((p) => isScalar(p.key) && p.key.value === name);
  const key = entries.items[i]?.key;
  const next = entries.items[i + 1]?.key;
  if (!isScalar(key) || !key.commentBefore || !isScalar(next) || key.commentBefore.toLowerCase().includes(name)) return;
  next.commentBefore = [key.commentBefore, next.commentBefore].filter(Boolean).join("\n");
  next.spaceBefore = key.spaceBefore;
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
