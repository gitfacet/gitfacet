import { isMap, isScalar, isSeq, parseDocument, type YAMLMap } from "yaml";
import { IDENTITIES_PATH, IDENTITIES_VERSION, MAX_NAME, NAME_RE, SERVICE_PREFIX, USERS_PATH, type Identity } from "./identities.ts";
import { classifyPushFailure, PUSH_FAILURE_TEXT, type PushFailure } from "./permissions-edit.ts";
import { replicaName } from "./workspace-paths.ts";

const REPO_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/;
const ACL_PRINCIPAL_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/;
const IDENTITIES_ROOT_KEYS = new Set(["version", "identities"]);
const USERS_ROOT_KEYS = new Set(["version", "users"]);
const IDENTITIES_ENTRY_KEYS = new Set(["type", "admin", "iss", "sub", "email", "owner"]);
const USERS_ENTRY_KEYS = new Set(["admin", "iss", "sub", "email"]);
const GROUP_ROOT_KEYS = new Set(["version", "owners", "members"]);
const PERM_ROOT_KEYS = new Set(["version", "inherit", "push_mode", "history_on_grant", "grants", "files"]);
const PERM_SCOPE_KEYS = new Set(["inherit", "push_mode", "history_on_grant", "grants"]);
const ROLES = new Set(["read", "write", "admin"]);

export type BootstrapIdentity = { sub: string; emails?: string[]; verifiedEmails?: string[]; email?: string | null };
export type BootstrapStatus = "ready" | "empty_repo" | "needs_bootstrap" | "needs_member" | "invalid_directory";

export type RepoBootstrapInspection = {
  status: BootstrapStatus;
  memberName: string | null;
  isAdmin: boolean;
  hasRootPermissions: boolean | null;
  directoryPath: string | null;
  error?: string;
};

function cleanName(raw: string, fallback: string): string {
  let name = raw.toLowerCase().replace(/[^a-z0-9._-]+/g, "-").replace(/^[._-]+/, "");
  if (!name || name.startsWith(SERVICE_PREFIX)) name = fallback;
  name = name.replace(/[^a-z0-9][^a-z0-9._-]*$/g, "").slice(0, MAX_NAME);
  if (!name || !/^[a-z0-9]/.test(name) || name.startsWith(SERVICE_PREFIX)) name = fallback;
  return name.slice(0, MAX_NAME);
}

/** Derives a stable ACL identity and makes it unique against existing directory keys. */
export function deriveDirectoryUsername(email: string | null | undefined, existingNames: Iterable<string> = [], fallback = "member"): string {
  const base = cleanName((email ?? "").split("@")[0], cleanName(fallback, "member"));
  const taken = new Set([...existingNames].map((n) => n.toLowerCase()));
  if (!taken.has(base)) return base;
  for (let i = 2; i < 10000; i++) {
    const suffix = `-${i}`;
    const candidate = `${base.slice(0, Math.max(1, MAX_NAME - suffix.length))}${suffix}`;
    if (!taken.has(candidate)) return candidate;
  }
  return `${base.slice(0, 62)}-x`;
}

/** Returns an error message, or null for a valid ACL directory username. */
export function validateDirectoryUsername(name: string): string | null {
  if (typeof name !== "string" || name.length < 1 || name.length > MAX_NAME) return "Use 1–64 lowercase letters, digits, dots, dashes or underscores.";
  if (!NAME_RE.test(name)) return "Use lowercase letters, digits, dots, dashes or underscores, starting with a letter or digit.";
  if (name.startsWith(SERVICE_PREFIX)) return "The agent- prefix is reserved.";
  return null;
}

export function validateNewRepoName(raw: string): { ok: true; name: string } | { ok: false; error: string } {
  const name = typeof raw === "string" ? raw.trim() : "";
  if (!REPO_NAME.test(name)) return { ok: false, error: "Use 1–100 letters, digits, dots, dashes or underscores, starting with a letter or digit." };
  if (name === "." || name === "..") return { ok: false, error: "Choose a different repository name." };
  if (name.toLowerCase().endsWith(".git")) return { ok: false, error: "Repository names cannot end in .git." };
  return { ok: true, name };
}

/** Builds the least-privilege GitHub page where an administrator creates the repository. */
export function buildCreateRepoUrl(input: { webUrl: string; accountLogin: string; accountType: "Organization" | "User" | string; repoName: string; templateRepo?: string | null; visibility?: "private" | "public" }): string {
  const web = input.webUrl.replace(/\/+$/, "");
  const template = input.templateRepo?.trim();
  const templateOk = !!template && /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(template) && template.split("/").every((s) => s !== "." && s !== ".." && !s.startsWith(".") && !s.endsWith(".git"));
  if (templateOk) return `${web}/${template}/generate`;
  const visibility = input.visibility ?? "private";
  if (input.accountType === "Organization") return `${web}/organizations/${encodeURIComponent(input.accountLogin)}/repositories/new?name=${encodeURIComponent(input.repoName)}&visibility=${visibility}`;
  return `${web}/new?name=${encodeURIComponent(input.repoName)}&visibility=${visibility}`;
}

function identityEmails(identity: BootstrapIdentity): string[] {
  return [...new Set([...(identity.emails ?? []), ...(identity.verifiedEmails ?? []), ...(identity.email ? [identity.email] : [])].map((e) => e.trim().toLowerCase()).filter(Boolean))];
}

function normalizeIssuer(issuerUrl: string | null | undefined): string | undefined {
  const trimmed = issuerUrl?.trim().replace(/\/+$/, "");
  return trimmed ? trimmed : undefined;
}

function readOptionalString(map: YAMLMap, key: string): { ok: true; value: string | undefined } | { ok: false } {
  if (!map.has(key)) return { ok: true, value: undefined };
  const node = map.get(key, true);
  if (!isScalar(node)) return { ok: false };
  if (node.value === null || node.value === undefined) return { ok: true, value: undefined };
  if (typeof node.value !== "string") return { ok: false };
  const trimmed = node.value.trim();
  return { ok: true, value: trimmed ? trimmed : undefined };
}

function readBoolean(map: YAMLMap, key: string, defaultValue = false): { ok: true; value: boolean } | { ok: false } {
  if (!map.has(key)) return { ok: true, value: defaultValue };
  const node = map.get(key, true);
  if (!isScalar(node) || typeof node.value !== "boolean") return { ok: false };
  return { ok: true, value: node.value };
}

/** Validates a directory document with the same rules as `server/crates/acl/src/parse.rs`. */
function validDirectory(text: string, format: "identities" | "users"): { entries: Identity[]; admins: string[] } | null {
  const doc = parseDocument(text, { uniqueKeys: true });
  if (doc.errors.length > 0 || !isMap(doc.contents)) return null;

  const expectedVersion = format === "identities" ? IDENTITIES_VERSION : 2;
  const entriesKey = format === "identities" ? "identities" : "users";
  const allowedRootKeys = format === "identities" ? IDENTITIES_ROOT_KEYS : USERS_ROOT_KEYS;
  const allowedEntryKeys = format === "identities" ? IDENTITIES_ENTRY_KEYS : USERS_ENTRY_KEYS;

  for (const pair of doc.contents.items) {
    if (!isScalar(pair.key) || typeof pair.key.value !== "string" || !allowedRootKeys.has(pair.key.value)) return null;
  }

  const versionNode = doc.contents.get("version", true);
  if (!isScalar(versionNode) || typeof versionNode.value !== "number" || versionNode.value !== expectedVersion) return null;

  const entriesNode = doc.contents.get(entriesKey, true);
  if (entriesNode !== undefined && !(isScalar(entriesNode) && entriesNode.value === null) && !isMap(entriesNode)) return null;
  const rawItems = isMap(entriesNode) ? entriesNode.items : [];

  const entries: Identity[] = [];
  const byName = new Map<string, Identity>();
  const subjects = new Map<string, Set<string>>();
  const emails = new Set<string>();

  for (const pair of rawItems) {
    if (!isScalar(pair.key) || typeof pair.key.value !== "string" || !isMap(pair.value)) return null;
    const name = pair.key.value;
    if (name.length < 1 || name.length > MAX_NAME || name !== name.toLowerCase() || !NAME_RE.test(name)) return null;

    for (const entryPair of pair.value.items) {
      if (!isScalar(entryPair.key) || typeof entryPair.key.value !== "string" || !allowedEntryKeys.has(entryPair.key.value)) return null;
    }

    let type: Identity["type"] = "user";
    if (format === "identities" && pair.value.has("type")) {
      const typeNode = pair.value.get("type", true);
      if (!isScalar(typeNode) || (typeNode.value !== "user" && typeNode.value !== "service")) return null;
      type = typeNode.value;
    }
    const isService = type === "service";
    if (isService !== name.startsWith(SERVICE_PREFIX)) return null;

    const adminRes = readBoolean(pair.value, "admin", false);
    const issRes = readOptionalString(pair.value, "iss");
    const subRes = readOptionalString(pair.value, "sub");
    const emailRes = readOptionalString(pair.value, "email");
    const ownerRes = format === "identities" ? readOptionalString(pair.value, "owner") : { ok: true as const, value: undefined };
    if (!adminRes.ok || !issRes.ok || !subRes.ok || !emailRes.ok || !ownerRes.ok) return null;

    if ((issRes.value && CONTROL_CHARS.test(issRes.value)) || (subRes.value && CONTROL_CHARS.test(subRes.value)) || (emailRes.value && CONTROL_CHARS.test(emailRes.value))) {
      return null;
    }

    const iss = normalizeIssuer(issRes.value);
    const sub = subRes.value;
    const email = emailRes.value?.toLowerCase();
    const owner = ownerRes.value;
    const admin = adminRes.value;

    if (isService) {
      if (!sub || email !== undefined || admin) return null;
    } else {
      if (owner !== undefined || (!sub && !email)) return null;
    }

    if (sub !== undefined && sub.length > 255) return null;
    if (email !== undefined && !email.includes("@")) return null;

    if (sub !== undefined) {
      const issKey = iss ?? "";
      const seenSubs = subjects.get(issKey) ?? new Set<string>();
      if (seenSubs.has(sub)) return null;
      seenSubs.add(sub);
      subjects.set(issKey, seenSubs);
    }
    if (email !== undefined) {
      if (emails.has(email)) return null;
      emails.add(email);
    }

    const entry: Identity = {
      name,
      type,
      admin,
      ...(iss !== undefined ? { iss } : {}),
      ...(sub !== undefined ? { sub } : {}),
      ...(email !== undefined ? { email } : {}),
      ...(owner !== undefined ? { owner } : {}),
    };
    entries.push(entry);
    byName.set(name, entry);
  }

  for (const entry of entries) {
    if (entry.owner !== undefined) {
      const target = byName.get(entry.owner);
      if (!target || target.type !== "user") return null;
    }
  }

  return { entries, admins: entries.filter((e) => e.type === "user" && e.admin).map((e) => e.name) };
}

function matchDirectoryCaller(entries: Identity[], identity: BootstrapIdentity, issuerUrl?: string | null): Identity | null {
  const normIss = normalizeIssuer(issuerUrl);
  const issMatches = (e: Identity) => !e.iss || !normIss || e.iss === normIss;
  const users = entries.filter((e) => e.type === "user");
  const bySub = users.find((e) => e.sub === identity.sub && issMatches(e));
  if (bySub) return bySub;
  const emails = new Set(identityEmails(identity));
  return users.find((e) => !e.sub && e.email && emails.has(e.email) && issMatches(e)) ?? null;
}

const INVALID_DIRECTORY_ERROR = "The repository has an invalid GitFacet directory. Fix it in Git before using GitFacet.";
const EXISTING_ACL_CONFLICT_ERROR = "Existing .permissions or .org/groups files contain errors or reference named principals without a directory. Create .org/identities.yaml in Git with every referenced identity.";

export type ExistingRepoAcl = { permFiles: { path: string; text: string }[]; groupFiles: { path: string; text: string }[] };

function readStringList(map: YAMLMap, key: string): { ok: true; items: string[] } | { ok: false } {
  if (!map.has(key)) return { ok: true, items: [] };
  const node = map.get(key, true);
  if (isScalar(node) && node.value === null) return { ok: true, items: [] };
  if (!isSeq(node)) return { ok: false };
  const items: string[] = [];
  for (const item of node.items) {
    if (!isScalar(item) || typeof item.value !== "string") return { ok: false };
    items.push(item.value);
  }
  return { ok: true, items };
}

function validFileKey(name: string): boolean {
  return name.length > 0 && !name.includes("/") && !/[*?[\]]/.test(name) && name !== ".permissions" && name !== "." && name !== "..";
}

function checkPermScope(map: YAMLMap, path: string, label: string, validGroups: Set<string>, problems: string[]): void {
  const inheritRes = readBoolean(map, "inherit", true);
  if (!inheritRes.ok) problems.push(`${path} ${label}: invalid inherit`);

  if (map.has("push_mode")) {
    const pushMode = map.get("push_mode", true);
    if (!(isScalar(pushMode) && (pushMode.value === null || pushMode.value === "direct" || pushMode.value === "pr"))) {
      problems.push(`${path} ${label}: invalid push_mode`);
    }
  }
  if (map.has("history_on_grant")) {
    const history = map.get("history_on_grant", true);
    if (!(isScalar(history) && (history.value === null || history.value === "none" || history.value === "full"))) {
      problems.push(`${path} ${label}: invalid history_on_grant`);
    }
  }
  if (map.has("grants")) {
    const grants = map.get("grants", true);
    if (!(isScalar(grants) && grants.value === null)) {
      if (!isMap(grants)) {
        problems.push(`${path} ${label}: grants must be a map`);
      } else {
        for (const item of grants.items) {
          if (!isScalar(item.key) || typeof item.key.value !== "string" || !isScalar(item.value) || typeof item.value.value !== "string" || !ROLES.has(item.value.value)) {
            problems.push(`${path} ${label}: invalid grant entry`);
            continue;
          }
          const principal = item.key.value;
          if (principal === "@all") continue;
          if (principal.startsWith("@")) {
            const group = principal.slice(1);
            if (!ACL_PRINCIPAL_NAME.test(group) || !validGroups.has(group)) {
              problems.push(`${path} ${label}: unknown or invalid group "${principal}"`);
            }
          } else {
            problems.push(`${path} ${label}: "${principal}" requires an existing ${IDENTITIES_PATH}`);
          }
        }
      }
    }
  }
}

/** Validates existing `.permissions` and `.org/groups/` files before creating a single-user bootstrap directory. */
export function existingAclProblems(acl: ExistingRepoAcl): string[] {
  const problems: string[] = [];
  const validGroups = new Set<string>();

  for (const file of acl.groupFiles) {
    const groupName = file.path.replace(/^\.org\/groups\//, "").replace(/\.ya?ml$/, "");
    if (groupName === "all") continue;
    const doc = parseDocument(file.text, { uniqueKeys: true });
    if (doc.errors.length > 0 || !isMap(doc.contents)) {
      problems.push(`${file.path}: invalid group YAML`);
      continue;
    }
    const unknownKey = doc.contents.items.find((p) => !isScalar(p.key) || typeof p.key.value !== "string" || !GROUP_ROOT_KEYS.has(p.key.value));
    if (unknownKey) {
      problems.push(`${file.path}: unexpected key`);
      continue;
    }
    const versionNode = doc.contents.get("version", true);
    if (!isScalar(versionNode) || typeof versionNode.value !== "number" || !Number.isInteger(versionNode.value) || versionNode.value < 0 || versionNode.value > 255) {
      problems.push(`${file.path}: invalid version`);
      continue;
    }
    const ownersRes = readStringList(doc.contents, "owners");
    const membersRes = readStringList(doc.contents, "members");
    if (!ownersRes.ok || !membersRes.ok) {
      problems.push(`${file.path}: owners and members must be string lists`);
      continue;
    }
    validGroups.add(groupName);
    for (const member of membersRes.items) {
      problems.push(`${file.path}: "${member}" requires an existing ${IDENTITIES_PATH}`);
    }
  }

  for (const file of acl.permFiles) {
    const doc = parseDocument(file.text, { uniqueKeys: true });
    if (doc.errors.length > 0 || !isMap(doc.contents)) {
      problems.push(`${file.path}: invalid permissions YAML`);
      continue;
    }
    const unknownRoot = doc.contents.items.find((p) => !isScalar(p.key) || typeof p.key.value !== "string" || !PERM_ROOT_KEYS.has(p.key.value));
    if (unknownRoot) {
      problems.push(`${file.path}: unexpected root key`);
      continue;
    }
    const versionNode = doc.contents.get("version", true);
    const version = isScalar(versionNode) && typeof versionNode.value === "number" && (versionNode.value === 1 || versionNode.value === 2) ? versionNode.value : null;
    if (version === null) {
      problems.push(`${file.path}: invalid version`);
      continue;
    }
    checkPermScope(doc.contents, file.path, "folder", validGroups, problems);

    if (doc.contents.has("files")) {
      const filesNode = doc.contents.get("files", true);
      if (!(isScalar(filesNode) && filesNode.value === null)) {
        if (version !== 2) problems.push(`${file.path}: files: requires version: 2`);
        if (!isMap(filesNode)) {
          problems.push(`${file.path}: files must be a map`);
        } else {
          for (const pair of filesNode.items) {
            if (!isScalar(pair.key) || typeof pair.key.value !== "string" || !validFileKey(pair.key.value) || !isMap(pair.value)) {
              problems.push(`${file.path}: invalid files entry`);
              continue;
            }
            const name = pair.key.value;
            const badScopeKey = pair.value.items.find((p) => !isScalar(p.key) || typeof p.key.value !== "string" || !PERM_SCOPE_KEYS.has(p.key.value));
            if (badScopeKey) {
              problems.push(`${file.path} files["${name}"]: unexpected key`);
              continue;
            }
            checkPermScope(pair.value, file.path, `files["${name}"]`, validGroups, problems);
          }
        }
      }
    }
  }

  return problems;
}

export function inspectRepoBootstrap(input: {
  identitiesText?: string | null;
  usersText?: string | null;
  hasRootPermissions: boolean | null;
  identity: BootstrapIdentity;
  issuerUrl?: string | null;
  isEmptyRepo: boolean;
  existingAcl?: ExistingRepoAcl | null;
}): RepoBootstrapInspection {
  if (input.isEmptyRepo) {
    return { status: "empty_repo", memberName: null, isAdmin: true, hasRootPermissions: false, directoryPath: null };
  }
  const hasIdentities = input.identitiesText != null;
  const hasUsers = input.usersText != null;
  if (!hasIdentities && !hasUsers) {
    if (input.existingAcl && existingAclProblems(input.existingAcl).length > 0) {
      return { status: "invalid_directory", memberName: null, isAdmin: false, hasRootPermissions: null, directoryPath: null, error: EXISTING_ACL_CONFLICT_ERROR };
    }
    return { status: "needs_bootstrap", memberName: null, isAdmin: true, hasRootPermissions: input.hasRootPermissions, directoryPath: null };
  }
  if (hasIdentities && hasUsers) {
    return { status: "invalid_directory", memberName: null, isAdmin: false, hasRootPermissions: null, directoryPath: null, error: INVALID_DIRECTORY_ERROR };
  }
  const directoryPath = hasIdentities ? IDENTITIES_PATH : USERS_PATH;
  const parsed = validDirectory((hasIdentities ? input.identitiesText : input.usersText)!, hasIdentities ? "identities" : "users");
  if (!parsed) {
    return { status: "invalid_directory", memberName: null, isAdmin: false, hasRootPermissions: null, directoryPath: null, error: INVALID_DIRECTORY_ERROR };
  }
  const matched = matchDirectoryCaller(parsed.entries, input.identity, input.issuerUrl);
  if (matched) {
    return { status: "ready", memberName: matched.name, isAdmin: matched.admin, hasRootPermissions: null, directoryPath };
  }
  return { status: "needs_member", memberName: null, isAdmin: false, hasRootPermissions: null, directoryPath: null };
}

export type BootstrapFile = { path: string; text: string };

export class BootstrapError extends Error {
  code: "forbidden" | "issuer_missing";
  constructor(code: BootstrapError["code"], message: string) {
    super(message);
    this.name = "BootstrapError";
    this.code = code;
  }
}

const FORBIDDEN_EXISTING_DIRECTORY = "This repository already has a GitFacet directory. Only a repository super-admin can add members; workspace roles never widen repository rights.";

function renderIdentities(identity: BootstrapIdentity, issuerUrl: string, username: string, admin = true): string {
  const doc = parseDocument(`version: ${IDENTITIES_VERSION}\nidentities: {}\n`);
  const root = doc.contents as YAMLMap;
  root.set("version", IDENTITIES_VERSION);
  const value: Record<string, unknown> = {};
  if (admin) value.admin = true;
  const normIss = normalizeIssuer(issuerUrl);
  if (normIss) value.iss = normIss;
  value.sub = identity.sub;
  const email = (identity.email ?? identity.emails?.[0] ?? identity.verifiedEmails?.[0])?.trim().toLowerCase();
  if (email) value.email = email;
  root.set("identities", doc.createNode({ [username]: value }));
  return doc.toString({ lineWidth: 0 });
}

function renderPermissions(): string {
  const doc = parseDocument("version: 2\ngrants: {}\n");
  const root = doc.contents as YAMLMap;
  root.set("version", 2);
  root.set("grants", doc.createNode({ "@all": "read" }));
  return doc.toString({ lineWidth: 0 });
}

function selfValidateDirectory(text: string, identity: BootstrapIdentity, issuerUrl: string, username: string): void {
  const parsed = validDirectory(text, "identities");
  if (!parsed) throw new Error("Generated directory failed validation");
  const matched = matchDirectoryCaller(parsed.entries, identity, issuerUrl);
  if (!matched || matched.name !== username || !parsed.admins.includes(username)) {
    throw new Error("Generated directory failed validation");
  }
}

export function planBootstrapFiles(input: {
  status?: BootstrapStatus;
  hasPermissions?: boolean;
  identity: BootstrapIdentity;
  issuerUrl: string;
  username: string;
  isEmptyRepo?: boolean;
  existingAcl?: ExistingRepoAcl | null;
}): BootstrapFile[] {
  if (!input.issuerUrl.trim()) throw new BootstrapError("issuer_missing", "OIDC issuer is not configured.");
  const status = input.status ?? (input.isEmptyRepo ? "empty_repo" : "needs_bootstrap");
  if (status === "needs_member") throw new BootstrapError("forbidden", FORBIDDEN_EXISTING_DIRECTORY);
  if (status === "invalid_directory" || status === "ready") throw new Error("Repository does not need bootstrap");
  const nameError = validateDirectoryUsername(input.username);
  if (nameError) throw new Error(nameError);
  if (input.existingAcl && existingAclProblems(input.existingAcl).length > 0) {
    throw new Error("Existing .permissions or .org/groups files conflict with single-user bootstrap.");
  }

  const identities = renderIdentities(input.identity, input.issuerUrl, input.username, true);
  selfValidateDirectory(identities, input.identity, input.issuerUrl, input.username);

  const files: BootstrapFile[] = [{ path: IDENTITIES_PATH, text: identities }];
  if (!input.hasPermissions) files.push({ path: ".permissions", text: renderPermissions() });
  if (status === "empty_repo" || input.isEmptyRepo) files.push({ path: "README.md", text: "# Memory repository\n\nThis repository is ready for your team memory.\n" });
  return files;
}

export type BootstrapExecutionInspection = RepoBootstrapInspection & {
  sha: string | null;
  username: string;
  canDirectCommit: boolean;
  proposedFiles: BootstrapFile[];
  commitMessage: string;
  agentPrompt: string;
};

export function buildBootstrapAgentPrompt(input: {
  mode: "bootstrap" | "needs_member" | "invalid_directory";
  owner: string;
  name: string;
  branch: string;
  gatewayCloneUrl: string;
  identity: BootstrapIdentity;
  issuerUrl: string;
  username: string;
  identitiesYaml?: string | null;
  permissionsYaml?: string | null;
}): string {
  const email = (input.identity.email ?? input.identity.emails?.[0] ?? input.identity.verifiedEmails?.[0])?.trim() || "(none)";
  const normIss = normalizeIssuer(input.issuerUrl) ?? input.issuerUrl.trim();
  const yamlSnippet = input.mode === "bootstrap"
    ? (input.identitiesYaml ?? renderIdentities(input.identity, input.issuerUrl, input.username, true))
    : renderIdentities(input.identity, input.issuerUrl, input.username, false);

  let directoryInstruction: string;
  if (input.mode === "bootstrap") {
    directoryInstruction = `Create ${IDENTITIES_PATH} with this exact content:`;
  } else if (input.mode === "needs_member") {
    directoryInstruction = `This repository already has a GitFacet directory. Ask a repository super-admin to add your entry to ${IDENTITIES_PATH} (or open a pull request for them to review; if the repository still uses legacy ${USERS_PATH}, migrate it to ${IDENTITIES_PATH} version ${IDENTITIES_VERSION} and remove ${USERS_PATH}):`;
  } else {
    directoryInstruction = `The existing directory or access rules have YAML, version/schema, or principal errors. Repair or create ${IDENTITIES_PATH} as version: ${IDENTITIES_VERSION} (removing ${USERS_PATH} if both exist), preserve every valid existing identity and admin entry, declare any principals referenced by existing .permissions or .org/groups/*.yaml files, and ensure this signed-in identity entry is present:`;
  }

  return [
    input.mode === "needs_member" ? "Request or add your GitFacet identity in this repository." : "Initialize GitFacet access in this repository.",
    `Repository: ${input.owner}/${input.name}`,
    `Branch: ${input.branch}`,
    `Gateway clone URL: ${input.gatewayCloneUrl}`,
    "",
    "The signed-in identity is exact and must be preserved:",
    `iss: ${normIss}`,
    `sub: ${input.identity.sub}`,
    `email: ${email}`,
    `username: ${input.username}`,
    "",
    directoryInstruction,
    "```yaml",
    yamlSnippet.trimEnd(),
    "```",
    ...(input.mode === "bootstrap" && input.permissionsYaml
      ? ["", "Create .permissions only when it is missing with this exact content:", "```yaml", input.permissionsYaml.trimEnd(), "```"]
      : []),
    "",
    "Preserve every existing identity and admin entry. Do not overwrite unrelated files. If you lack write rights or the branch is protected, use a pull request.",
    "Verify with `gfct auth login`, then `git clone` the gateway URL and confirm your account can access the repository.",
  ].join("\n");
}

export function buildBootstrapInspection(input: {
  owner: string;
  name: string;
  branch: string;
  gatewayCloneUrl: string;
  sha: string | null;
  identitiesText?: string | null;
  usersText?: string | null;
  hasRootPermissions: boolean | null;
  existingAcl?: ExistingRepoAcl | null;
  identity: BootstrapIdentity;
  issuerUrl: string;
  username?: string;
}): BootstrapExecutionInspection {
  if (!input.issuerUrl.trim()) throw new BootstrapError("issuer_missing", "OIDC issuer is not configured.");
  const memberName = input.username ?? deriveDirectoryUsername(input.identity.email ?? input.identity.emails?.[0] ?? input.identity.verifiedEmails?.[0]);
  const result = inspectRepoBootstrap({
    identitiesText: input.identitiesText,
    usersText: input.usersText,
    hasRootPermissions: input.hasRootPermissions,
    identity: input.identity,
    issuerUrl: input.issuerUrl,
    isEmptyRepo: !input.sha,
    existingAcl: input.existingAcl,
  });
  const canDirectCommit = result.status === "empty_repo" || result.status === "needs_bootstrap";
  const proposedFiles = canDirectCommit
    ? planBootstrapFiles({
        status: result.status,
        hasPermissions: input.hasRootPermissions === true,
        identity: input.identity,
        issuerUrl: input.issuerUrl,
        username: memberName,
        isEmptyRepo: !input.sha,
        existingAcl: input.existingAcl,
      })
    : [];
  const identitiesYaml = canDirectCommit ? proposedFiles.find((f) => f.path === IDENTITIES_PATH)?.text ?? null : null;
  const permissionsYaml = canDirectCommit ? proposedFiles.find((f) => f.path === ".permissions")?.text ?? null : null;
  const promptMode = result.status === "needs_member" ? "needs_member" : result.status === "invalid_directory" ? "invalid_directory" : "bootstrap";
  const agentPrompt = result.status === "ready"
    ? ""
    : buildBootstrapAgentPrompt({
        mode: promptMode,
        owner: input.owner,
        name: input.name,
        branch: input.branch,
        gatewayCloneUrl: input.gatewayCloneUrl,
        identity: input.identity,
        issuerUrl: input.issuerUrl,
        username: memberName,
        identitiesYaml,
        permissionsYaml,
      });
  return {
    ...result,
    sha: input.sha,
    username: result.memberName ?? memberName,
    canDirectCommit,
    proposedFiles,
    commitMessage: canDirectCommit ? `chore(onboarding): initialize GitFacet access for ${memberName}` : "",
    agentPrompt,
  };
}

export type ExecuteRepoBootstrapRequest = {
  username?: string;
  identity: BootstrapIdentity;
  issuerUrl: string;
  authorEmail?: string;
};

export type ExecuteRepoBootstrapDeps = {
  inspect(username?: string): Promise<BootstrapExecutionInspection>;
  tryHeadSha(): Promise<string | null>;
  createMultiFileCommit(parent: string, files: BootstrapFile[], message: string, author?: { name: string; email: string }): Promise<{ sha: string }>;
  seedEmptyRepoFiles(files: BootstrapFile[], message: string, author?: { name: string; email: string }): Promise<{ sha: string }>;
  compareAndSwapBranch(before: string, after: string): Promise<void>;
  statusOf?(error: unknown): number | null;
  maxAttempts?: number;
};

export type ExecuteRepoBootstrapOutcome =
  | { ok: true; commitSha: string; files: string[]; memberName: string; attempts: number }
  | { ok: false; status: number; error: string; message: string };

const BOOTSTRAP_FAILURE_STATUS: Record<PushFailure, number> = { conflict: 409, moved: 409, protected: 409, no_write: 403, not_found: 404, unavailable: 503 };

function bootstrapFailure(failure: PushFailure): ExecuteRepoBootstrapOutcome {
  return { ok: false, status: BOOTSTRAP_FAILURE_STATUS[failure], error: failure, message: PUSH_FAILURE_TEXT[failure] };
}

/** Checks, commits, and compare-and-swaps a bootstrap without embedding HTTP or storage concerns. */
export async function executeRepoBootstrap(deps: ExecuteRepoBootstrapDeps, req: ExecuteRepoBootstrapRequest): Promise<ExecuteRepoBootstrapOutcome> {
  const attempts = deps.maxAttempts ?? 3;
  for (let attempt = 1; attempt <= attempts; attempt++) {
    let inspection: BootstrapExecutionInspection;
    try {
      inspection = await deps.inspect(req.username);
    } catch (error) {
      if (error instanceof BootstrapError) {
        return error.code === "forbidden"
          ? { ok: false, status: 403, error: error.code, message: error.message }
          : { ok: false, status: 503, error: "unavailable", message: error.message };
      }
      const status = deps.statusOf?.(error) ?? null;
      if (status === null) throw error;
      return bootstrapFailure(status === 0 ? "unavailable" : classifyPushFailure(status, String((error as Error).message ?? "")));
    }
    if (inspection.status === "ready") return { ok: false, status: 409, error: "already_configured", message: "This repository is already configured for your account." };
    if (inspection.status === "needs_member") return { ok: false, status: 403, error: "forbidden", message: FORBIDDEN_EXISTING_DIRECTORY };
    if (inspection.status === "invalid_directory") return { ok: false, status: 422, error: "invalid_directory", message: inspection.error ?? `Fix ${IDENTITIES_PATH} in Git before bootstrapping.` };
    if (!inspection.canDirectCommit || inspection.proposedFiles.length === 0) {
      return { ok: false, status: 403, error: "forbidden", message: FORBIDDEN_EXISTING_DIRECTORY };
    }
    const author = req.authorEmail ? { name: inspection.username, email: req.authorEmail } : undefined;
    try {
      const commit = inspection.sha
        ? await deps.createMultiFileCommit(inspection.sha, inspection.proposedFiles, inspection.commitMessage, author)
        : await deps.seedEmptyRepoFiles(inspection.proposedFiles, inspection.commitMessage, author);
      if (!inspection.sha) {
        return { ok: true, commitSha: commit.sha, files: inspection.proposedFiles.map((f) => f.path), memberName: inspection.username, attempts: attempt };
      }
      await deps.compareAndSwapBranch(inspection.sha, commit.sha);
      return { ok: true, commitSha: commit.sha, files: inspection.proposedFiles.map((f) => f.path), memberName: inspection.username, attempts: attempt };
    } catch (error) {
      const status = deps.statusOf?.(error) ?? null;
      if (status === null) throw error;
      const now = await deps.tryHeadSha().catch(() => null);
      if (now && now !== inspection.sha) continue;
      return bootstrapFailure(status === 0 ? "unavailable" : classifyPushFailure(status, String((error as Error).message ?? "")));
    }
  }
  return bootstrapFailure("moved");
}

export type BootstrapRouteRepo = { id: string; githubRepo: string; defaultBranch: string; enabled: boolean };
export type BootstrapRepoSource = { apiUrl: string; owner: string; name: string; branch: string; token: string };

export type BootstrapRouteDeps<Repo extends BootstrapRouteRepo = BootstrapRouteRepo> = {
  appOrigin(req: Request): string;
  currentSession(): Promise<{ userId: string; orgId?: string | null } | null>;
  isOrgAdmin(userId: string, orgId: string): Promise<boolean>;
  currentIdentity(): Promise<{ sub: string; emails: string[] } | null>;
  findOrgRepoById(orgId: string, id: string): Promise<Repo | null>;
  readToken(repo: Repo): Promise<string>;
  repoToken(repo: Repo): Promise<{ token: string }>;
  issuer(): string;
  githubApiUrl(): string;
  githubWebUrl(): string;
  gatewayUrl(): string;
  getWorkspaceSlug(orgId: string): Promise<string | null>;
  tryHeadSha(src: BootstrapRepoSource): Promise<string | null>;
  tryRawText(src: BootstrapRepoSource, sha: string, path: string): Promise<string | null>;
  loadAclFilesAt(src: BootstrapRepoSource, sha: string): Promise<ExistingRepoAcl>;
  createMultiFileCommit(src: BootstrapRepoSource, parent: string, files: BootstrapFile[], message: string, author?: { name: string; email: string }): Promise<{ sha: string }>;
  seedEmptyRepoFiles(src: BootstrapRepoSource, files: BootstrapFile[], message: string, author?: { name: string; email: string }): Promise<{ sha: string }>;
  compareAndSwapBranch(src: BootstrapRepoSource, before: string, after: string): Promise<void>;
  statusOf(err: unknown): number | null;
  isTokenError(err: unknown): boolean;
  isNoWriteTokenError(err: unknown): boolean;
};

type BootstrapContext<Repo extends BootstrapRouteRepo = BootstrapRouteRepo> = {
  orgId: string;
  identity: { sub: string; emails: string[] };
  repo: Repo;
  src: BootstrapRepoSource;
};

const bootstrapJson = (body: unknown, status = 200) => Response.json(body, { status, headers: { "Cache-Control": "no-store, private" } });
const bootstrapFail = (status: number, error: string, message?: string) => bootstrapJson({ error, ...(message ? { message } : {}) }, status);

async function bootstrapContext<Repo extends BootstrapRouteRepo>(id: string, write: boolean, deps: BootstrapRouteDeps<Repo>): Promise<BootstrapContext<Repo> | null> {
  const session = await deps.currentSession();
  if (!session?.orgId || !(await deps.isOrgAdmin(session.userId, session.orgId))) return null;
  const identity = await deps.currentIdentity();
  const repo = await deps.findOrgRepoById(session.orgId, id);
  if (!identity || !repo || !repo.enabled) return null;
  const token = write ? (await deps.repoToken(repo)).token : await deps.readToken(repo);
  const [owner, name] = repo.githubRepo.split("/");
  return { orgId: session.orgId, identity, repo, src: { apiUrl: deps.githubApiUrl(), owner, name, branch: repo.defaultBranch, token } };
}

async function inspectRouteBootstrap<Repo extends BootstrapRouteRepo>(ctx: BootstrapContext<Repo>, deps: BootstrapRouteDeps<Repo>, username?: string): Promise<BootstrapExecutionInspection> {
  const issuerUrl = deps.issuer();
  if (!issuerUrl) throw new BootstrapError("issuer_missing", "OIDC issuer is not configured.");
  const sha = await deps.tryHeadSha(ctx.src);
  const [identitiesText, usersText] = sha ? await Promise.all([deps.tryRawText(ctx.src, sha, IDENTITIES_PATH), deps.tryRawText(ctx.src, sha, USERS_PATH)]) : [null, null];
  const needsAclScan = !!sha && identitiesText === null && usersText === null;
  const existingAcl = needsAclScan ? await deps.loadAclFilesAt(ctx.src, sha) : null;
  const slug = await deps.getWorkspaceSlug(ctx.orgId);
  const gatewayCloneUrl = slug ? `${deps.gatewayUrl()}/${replicaName(slug, ctx.repo.githubRepo)}.git` : `${deps.gatewayUrl()}/${ctx.repo.githubRepo}.git`;
  return buildBootstrapInspection({
    owner: ctx.src.owner,
    name: ctx.src.name,
    branch: ctx.src.branch,
    gatewayCloneUrl,
    sha,
    identitiesText,
    usersText,
    hasRootPermissions: existingAcl ? existingAcl.permFiles.some((f) => f.path === ".permissions") : (!sha ? false : null),
    existingAcl,
    identity: { sub: ctx.identity.sub, emails: ctx.identity.emails },
    issuerUrl,
    username,
  });
}

/** Handles `GET /api/org/repos/[id]/bootstrap` with strict org-admin, ownership, and enabled checks. */
export async function handleBootstrapGet<Repo extends BootstrapRouteRepo>(req: Request, id: string, deps: BootstrapRouteDeps<Repo>): Promise<Response> {
  try {
    const c = await bootstrapContext(id, false, deps);
    if (!c) return bootstrapFail(404, "not_found");
    const rawUsername = new URL(req.url).searchParams.get("username") ?? undefined;
    if (rawUsername !== undefined && validateDirectoryUsername(rawUsername)) {
      return bootstrapFail(400, "invalid_username", validateDirectoryUsername(rawUsername)!);
    }
    const i = await inspectRouteBootstrap(c, deps, rawUsername);
    return bootstrapJson({
      status: i.status,
      branch: c.repo.defaultBranch,
      memberName: i.memberName ?? i.username,
      isAdmin: i.isAdmin,
      hasRootPermissions: i.hasRootPermissions,
      directoryPath: i.directoryPath,
      canDirectCommit: i.canDirectCommit,
      proposedFiles: i.proposedFiles,
      commitMessage: i.commitMessage,
      agentPrompt: i.agentPrompt,
      ...(i.error ? { error: i.error } : {}),
    });
  } catch (err) {
    if (err instanceof BootstrapError) {
      return bootstrapFail(err.code === "forbidden" ? 403 : 503, err.code === "forbidden" ? err.code : "unavailable", err.message);
    }
    const status = deps.statusOf(err);
    if (status === 404) return bootstrapFail(404, "not_found", PUSH_FAILURE_TEXT.not_found);
    if (status !== null) return bootstrapFail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
    console.error("bootstrap GET:", (err as Error).message);
    return bootstrapFail(503, "unavailable");
  }
}

/** Handles `POST /api/org/repos/[id]/bootstrap` with exact origin, org-admin, ownership, and confirmation checks. */
export async function handleBootstrapPost<Repo extends BootstrapRouteRepo>(req: Request, id: string, deps: BootstrapRouteDeps<Repo>): Promise<Response> {
  if (req.headers.get("origin") !== deps.appOrigin(req)) return bootstrapFail(403, "bad_origin");
  const body = (await req.json().catch(() => null)) as { confirm?: unknown; username?: unknown } | null;
  if (!body || body.confirm !== true || (body.username !== undefined && typeof body.username !== "string")) {
    return bootstrapFail(400, "invalid_request");
  }
  if (typeof body.username === "string" && validateDirectoryUsername(body.username)) {
    return bootstrapFail(400, "invalid_username", validateDirectoryUsername(body.username)!);
  }
  try {
    const c = await bootstrapContext(id, true, deps);
    if (!c) return bootstrapFail(404, "not_found");
    const result = await executeRepoBootstrap(
      {
        inspect: (username) => inspectRouteBootstrap(c, deps, username),
        tryHeadSha: () => deps.tryHeadSha(c.src),
        createMultiFileCommit: (parent, files, message, author) => deps.createMultiFileCommit(c.src, parent, files, message, author),
        seedEmptyRepoFiles: (files, message, author) => deps.seedEmptyRepoFiles(c.src, files, message, author),
        compareAndSwapBranch: (before, after) => deps.compareAndSwapBranch(c.src, before, after),
        statusOf: (err) => deps.statusOf(err),
      },
      { username: body.username as string | undefined, identity: { sub: c.identity.sub, emails: c.identity.emails }, issuerUrl: deps.issuer(), authorEmail: c.identity.emails[0] },
    );
    if (!result.ok) return bootstrapFail(result.status, result.error, result.message);
    return bootstrapJson({ ok: true, commitSha: result.commitSha, commitUrl: `${deps.githubWebUrl()}/${c.repo.githubRepo}/commit/${result.commitSha}`, files: result.files, memberName: result.memberName });
  } catch (err) {
    if (deps.isTokenError(err)) {
      const f: PushFailure = deps.isNoWriteTokenError(err) ? "no_write" : "unavailable";
      return bootstrapFail(f === "no_write" ? 403 : 503, f, PUSH_FAILURE_TEXT[f]);
    }
    console.error("bootstrap POST:", (err as Error).message);
    return bootstrapFail(503, "unavailable");
  }
}
