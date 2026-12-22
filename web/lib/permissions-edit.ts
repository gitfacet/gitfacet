// Editing a folder's .permissions from the web app: validation of the requested access, rewrite of
// the YAML (comments kept), and classification of GitHub's answer when the commit is pushed.
// Follows openspec/specs/format-permissions (fields, principals, size) and resolution-droits
// ("Rights on .permissions files": admin on the folder is required).
import { isMap, isScalar, parseDocument, type Document, type YAMLMap } from "yaml";
import { isService, type Org, type Role } from "./acl.ts";

export type DesiredGrant = { principal: string; role: Role };
export type DesiredAccess = { inherit: boolean; grants: DesiredGrant[] };

export const MAX_PERMISSIONS_BYTES = 65_536;
export const MAX_GRANTS = 500;
const ROLES = new Set<string>(["read", "write", "admin"]);
const IDENTITY = /^[a-z0-9][a-z0-9._-]*$/;
/** Keys of the historical v2 format that are read without effect and refused at push. */
export const NO_EFFECT_KEYS = ["push_mode", "history_on_grant", "owners"] as const;
const ALLOWED_KEYS = new Set(["version", "inherit", "grants", "symlinks"]);

export class EditError extends Error {
  code: "invalid" | "unsupported" | "no_changes";
  constructor(code: EditError["code"], message: string) {
    super(message);
    this.name = "EditError";
    this.code = code;
  }
}

/** Checks a principal against the format: identity, declared service account, @all, or an existing group. Returns an error or null. */
export function principalError(principal: string, org: Org): string | null {
  if (principal === "@all") return null;
  if (principal.startsWith("@")) {
    const name = principal.slice(1);
    return org.groups[name] ? null : `Unknown group "${name}": create .org/groups/${name}.yaml first`;
  }
  if (!IDENTITY.test(principal)) return `Invalid name "${principal}": use lowercase letters, digits, dots, dashes or underscores`;
  if (principal.startsWith("agent-") && !isService(org, principal)) return `Invalid name "${principal}": the agent- prefix is reserved for the service accounts of this repository`;
  return null;
}

/** Validates and normalizes the access requested by the client (unknown shape). */
export function parseDesired(input: unknown, org: Org): DesiredAccess {
  const body = input as { inherit?: unknown; grants?: unknown } | null;
  if (!body || typeof body.inherit !== "boolean" || !Array.isArray(body.grants)) throw new EditError("invalid", "Malformed request");
  if (body.grants.length > MAX_GRANTS) throw new EditError("invalid", `At most ${MAX_GRANTS} people or groups per folder`);
  const seen = new Set<string>();
  const grants: DesiredGrant[] = [];
  for (const g of body.grants as { principal?: unknown; role?: unknown }[]) {
    if (typeof g?.principal !== "string" || typeof g.role !== "string" || !ROLES.has(g.role)) throw new EditError("invalid", "Malformed grant");
    const err = principalError(g.principal, org);
    if (err) throw new EditError("invalid", err);
    // Same rule as the gateway (server/crates/acl): it could rewrite its own rights.
    if (g.role === "admin" && isService(org, g.principal)) throw new EditError("invalid", `${g.principal} is a service account: it can't have Full access`);
    if (seen.has(g.principal)) throw new EditError("invalid", `${g.principal} is listed twice`);
    seen.add(g.principal);
    grants.push({ principal: g.principal, role: g.role as Role });
  }
  return { inherit: body.inherit, grants };
}

/**
 * Why a folder's .permissions can't be saved from the web app, or null if it can.
 * `files:` entries change who can read a file; dropping them silently would widen access.
 */
export function blockedReason(text: string | null | undefined): string | null {
  if (!text) return null;
  const doc = parseDocument(text);
  if (doc.errors.length) return "This .permissions file has YAML errors: fix it in Git first.";
  const root = doc.contents;
  if (root && !isMap(root)) return "This .permissions file isn't a YAML dictionary: fix it in Git first.";
  const keys = isMap(root) ? root.items.map((p) => (isScalar(p.key) ? String(p.key.value) : "")) : [];
  if (keys.includes("files"))
    return "This file sets per-file access (files:), which the current format no longer accepts. Move restricted files into a subfolder with inherit: false, then edit here.";
  const unknown = keys.filter((k) => !ALLOWED_KEYS.has(k) && !(NO_EFFECT_KEYS as readonly string[]).includes(k));
  if (unknown.length) return `This file has keys the format doesn't accept (${unknown.join(", ")}): fix it in Git first.`;
  return null;
}

/** Keys that have no effect any more and that a save removes. */
export function droppedKeys(text: string | null | undefined): string[] {
  if (!text) return [];
  const root = parseDocument(text).contents;
  if (!isMap(root)) return [];
  return root.items.map((p) => (isScalar(p.key) ? String(p.key.value) : "")).filter((k) => (NO_EFFECT_KEYS as readonly string[]).includes(k));
}

function quotedKey(doc: Document, principal: string) {
  const key = doc.createNode(principal);
  if (isScalar(key)) key.type = "QUOTE_DOUBLE";
  return key;
}

/**
 * New content of the .permissions file: the old text with `version: 2`, `inherit` and `grants` set to
 * the desired access. Comments and the order of unchanged grants are kept; keys without effect are removed.
 */
/**
 * `root`: the repository root's file, which has nothing to inherit from. Below it, `inherit` is always
 * written out: the gateway (server/crates/acl) refuses a folder's file that leaves it implicit.
 */
export function renderPermissions(oldText: string | null, desired: DesiredAccess, isRoot = false): string {
  const blocked = blockedReason(oldText);
  if (blocked) throw new EditError("unsupported", blocked);
  const doc = parseDocument(oldText?.trim() ? oldText : "version: 2\n");
  if (!isMap(doc.contents)) doc.contents = doc.createNode({}) as unknown as typeof doc.contents;
  const root = doc.contents as YAMLMap;

  root.set("version", 2);
  for (const k of NO_EFFECT_KEYS) root.delete(k);

  if (root.has("inherit")) root.set("inherit", desired.inherit);
  else if (!desired.inherit || !isRoot) {
    // Right after `version`, where people look for it.
    const at = root.items.findIndex((p) => isScalar(p.key) && p.key.value === "version");
    root.items.splice(at + 1, 0, doc.createPair("inherit", desired.inherit));
  }

  const found: unknown = root.get("grants", true);
  let map: YAMLMap;
  if (isMap(found)) map = found;
  else {
    map = doc.createNode({}) as YAMLMap;
    root.set("grants", map);
  }
  const want = new Map(desired.grants.map((g) => [g.principal, g.role]));
  for (const item of [...map.items]) {
    const name = isScalar(item.key) ? String(item.key.value) : "";
    if (!want.has(name)) map.delete(item.key);
  }
  for (const [principal, role] of want) {
    const existing = map.items.find((p) => isScalar(p.key) && String(p.key.value) === principal);
    if (existing) {
      if (isScalar(existing.value)) existing.value.value = role;
      else existing.value = doc.createNode(role);
    } else map.add(doc.createPair(quotedKey(doc, principal), role));
  }
  map.flow = map.items.length === 0; // `grants: {}` when empty, block style otherwise

  // Order: version, inherit, grants first, as in the spec's examples.
  const order = ["version", "inherit", "grants"];
  root.items.sort((a, b) => {
    const ia = order.indexOf(isScalar(a.key) ? String(a.key.value) : "");
    const ib = order.indexOf(isScalar(b.key) ? String(b.key.value) : "");
    return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
  });

  const text = doc.toString({ lineWidth: 0 });
  if (new TextEncoder().encode(text).length > MAX_PERMISSIONS_BYTES) throw new EditError("invalid", `The file would exceed ${MAX_PERMISSIONS_BYTES} bytes`);
  if (oldText !== null && text === oldText) throw new EditError("no_changes", "Nothing changed");
  return text;
}

const ROLE_WORD: Record<Role, string> = { admin: "Full access", write: "Can edit", read: "Can view" };

/** Commit message describing the change in plain language. */
export function commitMessage(path: string, before: { inherit: boolean; grants: DesiredGrant[] }, after: DesiredAccess, by: string): string {
  const lines: string[] = [];
  const old = new Map(before.grants.map((g) => [g.principal, g.role]));
  const now = new Map(after.grants.map((g) => [g.principal, g.role]));
  for (const [p, r] of now) {
    const o = old.get(p);
    if (!o) lines.push(`- add ${p}: ${ROLE_WORD[r]}`);
    else if (o !== r) lines.push(`- ${p}: ${ROLE_WORD[o]} → ${ROLE_WORD[r]}`);
  }
  for (const [p] of old) if (!now.has(p)) lines.push(`- remove ${p}`);
  if (before.inherit !== after.inherit)
    lines.push(after.inherit ? "- inherit access from parent folders again" : "- stop inheriting access (only people listed here)");
  return `chore(permissions): update ${path}\n\n${lines.length ? lines.join("\n") : "- normalize the file"}\n\nSaved from GitFacet by ${by}.`;
}

/* ───────────────────────────── push failures ───────────────────────────── */

export type PushFailure =
  | "conflict" // the .permissions file changed since it was read
  | "moved" // the branch kept moving while saving (compare-and-swap lost every time)
  | "protected" // branch protection or a ruleset refuses direct commits
  | "no_write" // the GitHub App can't write to this repository
  | "not_found" // repository or branch gone
  | "unavailable"; // GitHub down, rate limit, network

/** Maps GitHub's answer to a PUT /contents call to a failure the UI can explain. */
export function classifyPushFailure(status: number, message: string): PushFailure {
  const m = message.toLowerCase();
  if (/protected branch|rule violation|ruleset|pull request|status check|required review|signed commit|push declined/.test(m)) return "protected";
  if (status === 409 || (status === 422 && /sha|does not match|wasn't supplied|is at/.test(m))) return "conflict";
  if (status === 403 && /rate limit/.test(m)) return "unavailable";
  if (status === 401 || status === 403) return "no_write";
  if (status === 404) return "not_found";
  return "unavailable";
}

export const PUSH_FAILURE_TEXT: Record<PushFailure, string> = {
  conflict: "Someone changed this .permissions file on main since you opened it. Reload to see their version, then make your change again.",
  moved: "main kept changing while GitFacet was saving, so nothing was written. Your changes are still here: try again.",
  protected:
    "main is protected on GitHub (branch protection or a ruleset), so GitFacet can't commit to it directly. Allow the GitFacet app to bypass the rule, or change the file through a pull request.",
  no_write: "The GitFacet GitHub App can't write to this repository. Check that it is installed with Contents: Read and write.",
  not_found: "The repository or its main branch can't be found on GitHub any more.",
  unavailable: "GitHub didn't answer. Your changes are still here: try saving again in a moment.",
};
