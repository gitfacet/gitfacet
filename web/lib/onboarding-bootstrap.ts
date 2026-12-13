import { isMap, isScalar, parseDocument, type Document, type YAMLMap } from "yaml";
import { directoryName, type DirectoryEntry, type Org } from "./acl.ts";
import { parseAdmins, parseDirectory } from "./parse.ts";
import { classifyPushFailure, PUSH_FAILURE_TEXT, type PushFailure } from "./permissions-edit.ts";

const DIRECTORY_NAME = /^[a-z0-9][a-z0-9._-]*$/;
const REPO_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/;

export type BootstrapIdentity = { sub: string; emails?: string[]; verifiedEmails?: string[]; email?: string | null };
export type BootstrapStatus = "ready" | "empty_repo" | "needs_bootstrap" | "needs_member" | "invalid_directory";

export type RepoBootstrapInspection = {
  status: BootstrapStatus;
  memberName: string | null;
  isAdmin: boolean;
  hasRootPermissions: boolean;
  error?: string;
};

function cleanName(raw: string, fallback: string): string {
  let name = raw.toLowerCase().replace(/[^a-z0-9._-]+/g, "-").replace(/^[._-]+/, "");
  if (!name || name.startsWith("agent-")) name = fallback;
  name = name.replace(/[^a-z0-9][^a-z0-9._-]*$/g, "").slice(0, 64);
  if (!name || !/^[a-z0-9]/.test(name) || name.startsWith("agent-")) name = fallback;
  return name.slice(0, 64);
}

/** Derives a stable ACL identity and makes it unique against existing directory keys. */
export function deriveDirectoryUsername(email: string | null | undefined, existingNames: Iterable<string> = [], fallback = "member"): string {
  const base = cleanName((email ?? "").split("@")[0], cleanName(fallback, "member"));
  const taken = new Set([...existingNames].map((n) => n.toLowerCase()));
  if (!taken.has(base)) return base;
  for (let i = 2; i < 10000; i++) {
    const suffix = `-${i}`;
    const candidate = `${base.slice(0, Math.max(1, 64 - suffix.length))}${suffix}`;
    if (!taken.has(candidate)) return candidate;
  }
  return `${base.slice(0, 62)}-x`;
}

/** Returns an error message, or null for a valid ACL directory username. */
export function validateDirectoryUsername(name: string): string | null {
  if (typeof name !== "string" || name.length < 1 || name.length > 64) return "Use 1–64 lowercase letters, digits, dots, dashes or underscores.";
  if (!DIRECTORY_NAME.test(name)) return "Use lowercase letters, digits, dots, dashes or underscores, starting with a letter or digit.";
  if (name.startsWith("agent-")) return "The agent- prefix is reserved.";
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
  return [...new Set([...(identity.emails ?? []), ...(identity.verifiedEmails ?? []), ...(identity.email ? [identity.email] : [])].filter(Boolean))];
}

function validDirectory(text: string): { entries: DirectoryEntry[]; admins: string[] } | null {
  const doc = parseDocument(text);
  if (doc.errors.length || !isMap(doc.contents)) return null;
  const version = doc.get("version", true);
  const users = doc.get("users", true);
  if (!isScalar(version) || Number(version.value) !== 2 || !isMap(users)) return null;
  for (const pair of users.items) {
    if (!isScalar(pair.key) || !isMap(pair.value)) return null;
    const name = String(pair.key.value);
    const type = pair.value.get("type", true);
    const isService = isScalar(type) && type.value === "service";
    if (!isService && validateDirectoryUsername(name)) return null;
    const sub = pair.value.get("sub", true);
    const email = pair.value.get("email", true);
    const admin = pair.value.get("admin", true);
    if (sub !== undefined && !isScalar(sub)) return null;
    if (email !== undefined && !isScalar(email)) return null;
    if (admin !== undefined && !isScalar(admin)) return null;
  }
  return { entries: parseDirectory(text), admins: parseAdmins(text) };
}

export function inspectRepoBootstrap(input: {
  hasUsersFile: boolean;
  usersText?: string | null;
  hasRootPermissions: boolean;
  rootPermissionsText?: string | null;
  identity: BootstrapIdentity;
  issuerUrl?: string | null;
  isEmptyRepo: boolean;
}): RepoBootstrapInspection {
  if (input.isEmptyRepo) return { status: "empty_repo", memberName: null, isAdmin: true, hasRootPermissions: input.hasRootPermissions };
  if (!input.hasUsersFile || input.usersText == null) return { status: "needs_bootstrap", memberName: null, isAdmin: true, hasRootPermissions: input.hasRootPermissions };
  const parsed = validDirectory(input.usersText);
  if (!parsed) return { status: "invalid_directory", memberName: null, isAdmin: false, hasRootPermissions: input.hasRootPermissions, error: "The repository has an invalid .org/users.yaml. Fix it in Git before bootstrapping." };
  const org: Org = { admins: parsed.admins, groups: {}, directory: parsed.entries };
  const memberName = directoryName(org, input.identity.sub, identityEmails(input.identity));
  if (memberName) return { status: "ready", memberName, isAdmin: parsed.admins.includes(memberName), hasRootPermissions: input.hasRootPermissions };
  return { status: "needs_member", memberName: null, isAdmin: false, hasRootPermissions: input.hasRootPermissions };
}

export type BootstrapFile = { path: string; text: string };

export class BootstrapError extends Error {
  code: "username_taken" | "issuer_missing";
  constructor(code: BootstrapError["code"], message: string) {
    super(message);
    this.name = "BootstrapError";
    this.code = code;
  }
}

function identityEntry(doc: Document, identity: BootstrapIdentity, issuerUrl: string, username: string, admin: boolean) {
  const value: Record<string, unknown> = { admin, iss: issuerUrl.replace(/\/+$/, ""), sub: identity.sub };
  const email = identity.email ?? identity.emails?.[0] ?? identity.verifiedEmails?.[0];
  if (email) value.email = email;
  return doc.createNode(value);
}

function renderUsers(existing: string | null | undefined, identity: BootstrapIdentity, issuerUrl: string, username: string): string {
  const doc = parseDocument(existing?.trim() ? existing : "version: 2\nusers: {}\n");
  if (!isMap(doc.contents)) doc.contents = doc.createNode({ version: 2, users: {} }) as unknown as typeof doc.contents;
  const root = doc.contents as YAMLMap;
  root.set("version", 2);
  const rawUsers: unknown = root.get("users", true);
  const users: YAMLMap = isMap(rawUsers) ? rawUsers : (doc.createNode({}) as YAMLMap);
  if (!isMap(rawUsers)) root.set("users", users);
  users.set(username, identityEntry(doc, identity, issuerUrl, username, true));
  return doc.toString({ lineWidth: 0 });
}

function renderPermissions(): string {
  const doc = parseDocument("version: 2\ngrants: {}\n");
  const root = doc.contents as YAMLMap;
  root.set("version", 2);
  root.set("grants", doc.createNode({ "@all": "read" }));
  return doc.toString({ lineWidth: 0 });
}

function selfValidateUsers(text: string, identity: BootstrapIdentity, username: string): void {
  if (!validDirectory(text)) throw new Error("Generated directory failed validation");
  const entries = parseDirectory(text);
  const admins = parseAdmins(text);
  const org: Org = { admins, groups: {}, directory: entries };
  if (directoryName(org, identity.sub, identityEmails(identity)) !== username || !admins.includes(username)) throw new Error("Generated directory failed validation");
}

export function planBootstrapFiles(input: {
  status?: BootstrapStatus;
  usersText?: string | null;
  hasPermissions?: boolean;
  permissionsText?: string | null;
  identity: BootstrapIdentity;
  issuerUrl: string;
  username: string;
  isEmptyRepo?: boolean;
}): BootstrapFile[] {
  if (!input.issuerUrl.trim()) throw new BootstrapError("issuer_missing", "OIDC issuer is not configured.");
  const status = input.status ?? (input.isEmptyRepo ? "empty_repo" : "needs_bootstrap");
  const nameError = validateDirectoryUsername(input.username);
  if (nameError) throw new Error(nameError);
  if (status === "invalid_directory" || status === "ready") throw new Error("Repository does not need bootstrap");
  if (status === "needs_member") {
    const existing = new Set((input.usersText ? parseDirectory(input.usersText) : []).map((e) => e.name.toLowerCase()));
    if (existing.has(input.username.toLowerCase())) throw new BootstrapError("username_taken", `The directory username "${input.username}" is already in use.`);
    const users = renderUsers(input.usersText, input.identity, input.issuerUrl, input.username);
    selfValidateUsers(users, input.identity, input.username);
    return [{ path: ".org/users.yaml", text: users }];
  }
  const users = renderUsers(null, input.identity, input.issuerUrl, input.username);
  const files: BootstrapFile[] = [{ path: ".org/users.yaml", text: users }];
  if (!input.hasPermissions) files.push({ path: ".permissions", text: renderPermissions() });
  if (status === "empty_repo" || input.isEmptyRepo) files.push({ path: "README.md", text: "# Memory repository\n\nThis repository is ready for your team memory.\n" });
  selfValidateUsers(users, input.identity, input.username);
  return files;
}

export type BootstrapExecutionInspection = RepoBootstrapInspection & {
  sha: string | null;
  username: string;
  proposedFiles: BootstrapFile[];
  commitMessage: string;
  agentPrompt: string;
};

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
  setRepoEnabled(): Promise<void>;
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
      if (error instanceof BootstrapError) return error.code === "username_taken" ? { ok: false, status: 409, error: error.code, message: error.message } : { ok: false, status: 503, error: "unavailable", message: error.message };
      const status = deps.statusOf?.(error) ?? null;
      if (status === null) throw error;
      return bootstrapFailure(status === 0 ? "unavailable" : status === 422 ? "protected" : classifyPushFailure(status, String((error as Error).message ?? "")));
    }
    if (inspection.status === "ready") return { ok: false, status: 409, error: "already_configured", message: "This repository is already configured for your account." };
    if (inspection.status === "invalid_directory") return { ok: false, status: 422, error: "invalid_directory", message: inspection.error ?? "Fix .org/users.yaml in Git before bootstrapping." };
    const author = req.authorEmail ? { name: inspection.username, email: req.authorEmail } : undefined;
    try {
      const commit = inspection.sha
        ? await deps.createMultiFileCommit(inspection.sha, inspection.proposedFiles, inspection.commitMessage, author)
        : await deps.seedEmptyRepoFiles(inspection.proposedFiles, inspection.commitMessage, author);
      if (!inspection.sha) {
        await deps.setRepoEnabled();
        return { ok: true, commitSha: commit.sha, files: inspection.proposedFiles.map((f) => f.path), memberName: inspection.username, attempts: attempt };
      }
      await deps.compareAndSwapBranch(inspection.sha, commit.sha);
      await deps.setRepoEnabled();
      return { ok: true, commitSha: commit.sha, files: inspection.proposedFiles.map((f) => f.path), memberName: inspection.username, attempts: attempt };
    } catch (error) {
      const status = deps.statusOf?.(error) ?? null;
      if (status === null) throw error;
      const now = await deps.tryHeadSha().catch(() => null);
      if (inspection.sha && now && now !== inspection.sha) continue;
      return bootstrapFailure(status === 0 ? "unavailable" : status === 422 ? "protected" : classifyPushFailure(status, String((error as Error).message ?? "")));
    }
  }
  return bootstrapFailure("moved");
}

export function buildBootstrapAgentPrompt(input: {
  owner: string;
  name: string;
  branch: string;
  gatewayCloneUrl: string;
  identity: BootstrapIdentity;
  issuerUrl: string;
  username: string;
  usersYaml: string;
  permissionsYaml?: string | null;
  invalidDirectory?: boolean;
}): string {
  const email = input.identity.email ?? input.identity.emails?.[0] ?? input.identity.verifiedEmails?.[0] ?? "(none)";
  const usersYaml = input.invalidDirectory
    ? renderUsers(null, input.identity, input.issuerUrl, input.username)
    : input.usersYaml;
  const usersInstruction = input.invalidDirectory
    ? "The existing .org/users.yaml has YAML or version/schema errors. Repair it to version: 2, keep any valid existing users and admins, and ensure this signed-in admin entry is present:"
    : "Create or update .org/users.yaml with this exact content:";
  return [
    "Initialize GitFacet access in this repository.",
    `Repository: ${input.owner}/${input.name}`,
    `Branch: ${input.branch}`,
    `Gateway clone URL: ${input.gatewayCloneUrl}`,
    "",
    "The signed-in workspace admin identity is exact and must be preserved:",
    `iss: ${input.issuerUrl}`,
    `sub: ${input.identity.sub}`,
    `email: ${email}`,
    `username: ${input.username}`,
    "",
    usersInstruction,
    "```yaml",
    usersYaml.trimEnd(),
    "```",
    ...(input.permissionsYaml ? ["", "Create .permissions only when it is missing with this exact content:", "```yaml", input.permissionsYaml.trimEnd(), "```"] : []),
    "",
    "Preserve every existing user and admin entry. Do not overwrite unrelated files. If the branch is protected, use a pull request.",
    "Verify with `gfct auth login`, then `git clone` the gateway URL and confirm the signed-in admin can access the repository.",
  ].join("\n");
}

