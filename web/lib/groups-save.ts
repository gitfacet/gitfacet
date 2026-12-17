// Creating, changing and deleting a group (`.org/groups/<name>.yaml`) as one commit on the served
// branch, with the same compare-and-swap and reviewed digest as the directory (identities-save.ts).
// Only a repository admin of the head may do it, like a push of `.org/` through the gateway, which
// checks every rule here again.
import { isMap, isScalar, parseDocument } from "yaml";
import { rootAdmins, type RepoModel } from "./acl.ts";
import { CHANGED_MESSAGE, commitPreview, digestOf, type CommitPreview, type FileChange } from "./commit-preview.ts";
import { dropOwners, DROPPED_GROUP_KEY } from "./group-file.ts";
import { ALL_GROUP, GROUP_RE, GROUPS_DIR, groupNameError, MAX_MEMBERS, type GroupRequest } from "./groups.ts";
import { IdentityError, NAME_RE } from "./identities.ts";
import { fromGitHubError, fromIdentityError, MAX_ATTEMPTS, mayEditDirectory, type Caller, type Failure, type IdentityDeps, type IdentityReadDeps, type SaveOutcome } from "./identities-save.ts";
import { PUSH_FAILURE_TEXT } from "./permissions-edit.ts";

/** Keys the gateway accepts in a group file. `owners` has no effect: only repository admins change `.org/`. */
const KEYS = new Set(["version", "members"]);
const DROPPED = DROPPED_GROUP_KEY;

/** The request in a route's body, or why it isn't one. */
export function parseGroupRequest(body: unknown): GroupRequest {
  const b = (body ?? {}) as { action?: unknown; name?: unknown; members?: unknown };
  const name = typeof b.name === "string" ? b.name.trim() : "";
  if (b.action === "delete") {
    if (!name) throw new IdentityError("invalid", "Which group?");
    return { action: "delete", name };
  }
  if (b.action !== "create" && b.action !== "update") throw new IdentityError("invalid", "Unknown change.");
  const bad = groupNameError(name);
  if (bad) throw new IdentityError("invalid", bad);
  if (!Array.isArray(b.members) || b.members.length > MAX_MEMBERS || !b.members.every((m) => typeof m === "string" && NAME_RE.test(m)))
    throw new IdentityError("invalid", "The members must be names from the directory.");
  return { action: b.action, name, members: [...new Set(b.members as string[])] };
}

type Plan = { changes: FileChange[]; files: { path: string; text: string | null }[]; message: string };

const pathOf = (model: RepoModel, name: string) =>
  model.entries.find((e) => e.type === "file" && GROUP_RE.exec(e.path)?.[1] === name)?.path ?? null;

/** The group file with `members`, its comments kept, and the keys without effect removed. */
export function renderGroup(path: string, before: string | null, members: string[]): string {
  const doc = parseDocument(before ?? "version: 1\n");
  if (doc.errors.length || !isMap(doc.contents)) throw new IdentityError("invalid", `${path} can't be read: fix it in Git first.`);
  const keys = doc.contents.items.map((p) => (isScalar(p.key) ? String(p.key.value) : ""));
  const unknown = keys.filter((k) => !KEYS.has(k) && k !== DROPPED);
  if (unknown.length) throw new IdentityError("invalid", `${path} has keys groups don't accept (${unknown.join(", ")}): fix it in Git first.`);
  if (doc.get("version") !== 1) throw new IdentityError("invalid", `${path} isn't a version 1 group file: fix it in Git first.`);
  dropOwners(doc.contents);
  doc.set("members", doc.createNode(members));
  return doc.toString();
}

/** Who holds Full access to a folder's own rules after the change, a group counting while it has members. */
function holdsAdmin(principals: string[], groups: Record<string, string[]>, everyone: number): boolean {
  return principals.some((p) => (p === `@${ALL_GROUP}` ? everyone > 0 : p.startsWith("@") ? (groups[p.slice(1)] ?? []).length > 0 : true));
}

/** The commit a group change makes at a head, read with `read`. Writes nothing. */
export async function planGroupChange(read: (path: string) => Promise<string>, model: RepoModel, req: GroupRequest): Promise<Plan> {
  if (req.name === ALL_GROUP) throw new IdentityError("invalid", groupNameError(ALL_GROUP)!);
  const existing = pathOf(model, req.name);
  if (req.action === "create" && existing) throw new IdentityError("exists", `@${req.name} already exists.`);
  if (req.action !== "create" && !existing) throw new IdentityError("not_found", `There's no group @${req.name}.`);
  const path = existing ?? `${GROUPS_DIR}/${req.name}.yaml`;
  const before = existing ? await read(existing) : null;
  const directory = model.org.directory ?? [];
  const principal = `@${req.name}`;
  const grants = Object.values(model.perms).filter((p) => p.folder.grants.some((g) => g.principal === principal));

  if (req.action === "delete") {
    // The gateway refuses it; the folders stay unnamed, some may be hidden from the caller.
    if (grants.length) throw new IdentityError("invalid", `@${req.name} is still used by folder rules: remove those grants first.`);
    const message = `Delete group @${req.name}`;
    return { changes: [{ path, before, after: "" }], files: [{ path, text: null }], message };
  }

  const known = new Set(directory.map((e) => e.name));
  const unknown = req.members.filter((m) => !known.has(m));
  if (unknown.length) throw new IdentityError("invalid", `${unknown.join(", ")} ${unknown.length === 1 ? "isn't" : "aren't"} in the directory.`);
  const services = new Set(directory.filter((e) => e.type === "service").map((e) => e.name));
  const admin = grants.some((p) => p.folder.grants.some((g) => g.principal === principal && g.role === "admin"));
  const bots = req.members.filter((m) => services.has(m));
  if (admin && bots.length) throw new IdentityError("invalid", `@${req.name} has Full access somewhere, which service accounts can't have (${bots.join(", ")}).`);

  // Nobody may be left without a way in: the repository's admins, and Full access of a folder that doesn't inherit.
  const groups = { ...model.org.groups, [req.name]: req.members };
  if (model.org.admins.length && !rootAdmins(model.perms[""], groups, directory).length)
    throw new IdentityError("last_admin", "This would leave the repository without an admin: give someone else Full access to the root folder first.");
  for (const p of grants) {
    if (p.folder.inherit) continue;
    const admins = p.folder.grants.filter((g) => g.role === "admin").map((g) => g.principal);
    if (holdsAdmin(admins, model.org.groups, directory.length) && !holdsAdmin(admins, groups, directory.length))
      throw new IdentityError("last_admin", `Nobody else would have Full access to a folder that doesn't inherit: give someone else Full access there first.`);
  }

  const after = renderGroup(path, before, req.members);
  const old: string[] = before === null ? [] : (parseDocument(before).toJS()?.members ?? []).map(String);
  const added = req.members.filter((m) => !old.includes(m));
  const removed = old.filter((m) => !req.members.includes(m));
  const dropped = before !== null && parseDocument(before).has(DROPPED);
  // Same members in the same order: rewriting only the layout would be a commit for nothing.
  if (before !== null && !dropped && old.join("\n") === req.members.join("\n"))
    throw new IdentityError("invalid", "Nothing to commit: the group already has these members.");
  const details =
    req.action === "create"
      ? [`- members: ${req.members.join(", ") || "none"}`]
      : [
          ...(added.length ? [`- add: ${added.join(", ")}`] : []),
          ...(removed.length ? [`- remove: ${removed.join(", ")}`] : []),
          ...(dropped ? [`- drop owners: it has no effect, only repository admins change .org/`] : []),
        ];
  const message = [`${req.action === "create" ? "Create" : "Update"} group @${req.name}`, details.join("\n")].filter(Boolean).join("\n\n");
  return { changes: [{ path, before, after }], files: [{ path, text: after }], message };
}

/** Repository admin of the head, or why the caller can't change groups. */
function mayEditGroups(model: RepoModel, caller: Caller): { ok: true; me: string } | Failure {
  const who = mayEditDirectory(model, caller);
  if (who.ok || who.message.includes("directory")) return who;
  return { ...who, message: "Only repository admins (Full access to the root folder) can change groups." };
}

/** The commit a group change would make, for a repository admin of the head. */
export async function previewGroupChange(deps: IdentityReadDeps, req: { change: GroupRequest; caller: Caller }): Promise<{ ok: true; preview: CommitPreview } | Failure> {
  try {
    const head = await deps.loadHead();
    const who = mayEditGroups(head.model, req.caller);
    if (!who.ok) return who;
    const plan = await planGroupChange((p) => deps.readText(head.sha, p), head.model, req.change);
    return { ok: true, preview: commitPreview(plan.changes, plan.message) };
  } catch (err) {
    if (err instanceof IdentityError) return fromIdentityError(err);
    return fromGitHubError(deps, err);
  }
}

/** Commits a group change, only if it is still exactly the one reviewed (`digest`). */
export async function saveGroupChange(deps: IdentityDeps, req: { change: GroupRequest; caller: Caller; digest: string }): Promise<SaveOutcome> {
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt++) {
    let head: { sha: string; model: RepoModel };
    try {
      head = await deps.loadHead();
    } catch (err) {
      return fromGitHubError(deps, err);
    }
    // Rights and contents are checked on the exact commit the new commit will sit on.
    const who = mayEditGroups(head.model, req.caller);
    if (!who.ok) return who;
    let plan: Plan;
    try {
      plan = await planGroupChange((p) => deps.readText(head.sha, p), head.model, req.change);
      if (digestOf(plan.changes, plan.message) !== req.digest) throw new IdentityError("changed", CHANGED_MESSAGE);
    } catch (err) {
      if (err instanceof IdentityError) return fromIdentityError(err);
      return fromGitHubError(deps, err);
    }
    const email = req.caller.emails[0];
    try {
      const commit = await deps.createCommit(head.sha, { files: plan.files, message: plan.message, author: email ? { name: who.me, email } : undefined });
      await deps.compareAndSwap(head.sha, commit.sha);
      return { ok: true, commitSha: commit.sha, attempts: attempt };
    } catch (err) {
      if (deps.statusOf(err) === null) throw err;
      const now = await deps.headSha().catch(() => null);
      if (now && now !== head.sha) continue; // someone pushed in between: check again on the new head
      return fromGitHubError(deps, err);
    }
  }
  return { ok: false, status: 409, error: "moved", message: PUSH_FAILURE_TEXT.moved };
}
