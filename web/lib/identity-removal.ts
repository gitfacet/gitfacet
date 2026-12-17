// Removing someone from a repository for good: their directory entry and every rule that names them,
// in one commit. A rule naming someone the directory doesn't know invalidates the whole repository for
// the gateway (server/crates/acl), and a name left in a rule would give its access to whoever gets that
// name next, so nothing may be left behind. Files in their folders are not touched.
import { createHash } from "node:crypto";
import { isMap, isScalar, isSeq, parseDocument, type Document, type YAMLMap } from "yaml";
import type { PermFile, RepoModel } from "./acl.ts";
import { applyChange, IDENTITIES_PATH, IdentityError, parseIdentities, USERS_PATH, type DirectoryFile, type IdentityEdit } from "./identities.ts";
import { commitPreview, type CommitPreview, type FileChange } from "./commit-preview.ts";
import { dropOwners } from "./group-file.ts";
import { parseList, parsePermissions } from "./parse.ts";

const GROUP_RE = /^\.org\/groups\/([^/]+)\.ya?ml$/;

export type RemovalPlan = {
  edit: IdentityEdit;
  changes: FileChange[];
  /** What the commit does, in the app's words. */
  summary: {
    name: string;
    service: boolean;
    groups: string[];
    /** Those of `groups` with no member left. */
    emptied: string[];
    /** Folders where they lose an access given by name (`""`: the repository root). */
    folders: string[];
    /** Service accounts left without an owner. */
    services: string[];
    /** Folders only repository admins can open once the commit is in. */
  };
  /** Identifies the exact result, so what is committed is what was reviewed. */
  digest: string;
};

export type RemovalPreview = CommitPreview & { summary: RemovalPlan["summary"] };

export const toPreview = (p: RemovalPlan): RemovalPreview => ({ summary: p.summary, ...commitPreview(p.changes, p.edit.message, p.digest) });

function load(path: string, text: string): { doc: Document; root: YAMLMap } {
  const doc = parseDocument(text);
  if (doc.errors.length || !isMap(doc.contents)) throw new IdentityError("invalid", `${path} can't be read: fix it in Git first.`);
  return { doc, root: doc.contents as YAMLMap };
}

// Keeps lists as they are written: "- a" under its key, indented or not.
const render = (doc: Document, text: string) => doc.toString({ lineWidth: 0, indentSeq: !/^[A-Za-z_]+:[^\S\n]*\n-/m.test(text) });

/** Takes `name` out of the `grants:` of a map; `{}` when none is left, since an empty key isn't valid. */
function dropGrant(scope: unknown, name: string) {
  const grants = isMap(scope) ? scope.get("grants", true) : null;
  if (!isMap(grants)) return;
  for (const item of [...grants.items]) if (isScalar(item.key) && String(item.key.value) === name) grants.delete(item.key);
  if (grants.items.length === 0) grants.flow = true;
}

export function dropFromPermissions(path: string, text: string, name: string): string {
  const { doc, root } = load(path, text);
  dropGrant(root, name);
  const files = root.get("files", true);
  if (isMap(files)) for (const f of files.items) dropGrant(f.value, name);
  return render(doc, text);
}

export function dropFromGroup(path: string, text: string, name: string): string {
  const { doc, root } = load(path, text);
  // `owners` goes as a whole: the gateway refuses the key, so a file keeping it couldn't be pushed.
  dropOwners(root);
  const list = root.get("members", true);
  if (isSeq(list)) {
    list.items = list.items.filter((i) => !(isScalar(i) && String(i.value) === name));
    if (list.items.length === 0) list.flow = true;
  }
  return render(doc, text);
}

const grantsTo = (p: PermFile, name: string) => [p.folder, ...Object.values(p.files)].some((s) => s.grants.some((g) => g.principal === name));

/** The whole removal of `name` from the repository at a head, read with `read`. Writes nothing. */
export async function planRemoval(read: (path: string) => Promise<string>, dir: DirectoryFile | null, model: RepoModel, name: string): Promise<RemovalPlan> {
  const identities = dir ? parseIdentities(dir.text) : [];
  const services = identities.filter((i) => i.owner === name).map((i) => i.name);
  const base = applyChange(dir, { action: "remove", name }); // refuses an unknown name
  // Every rule and group naming them goes too: repository admins after this commit are those of
  // the root .permissions without them. The gateway refuses a state with none.
  if (model.org.admins.includes(name) && model.org.admins.every((a) => a === name))
    throw new IdentityError("last_admin", `${name} is the last repository admin: give someone else Full access to the root folder first.`);
  const service = identities.find((i) => i.name === name)?.type === "service";
  const directory = base.files.find((f) => f.path === IDENTITIES_PATH)!.text!;
  const changes: FileChange[] = [{ path: IDENTITIES_PATH, ...(dir!.path === USERS_PATH ? { from: USERS_PATH } : {}), before: dir!.text, after: directory }];

  const groupPaths = model.entries.filter((e) => e.type === "file" && GROUP_RE.test(e.path)).map((e) => e.path);
  const perms = Object.values(model.perms).filter((p) => grantsTo(p, name));
  const [groupTexts, permTexts] = await Promise.all([Promise.all(groupPaths.map(read)), Promise.all(perms.map((p) => read(p.path)))]);

  const groups: string[] = [];
  const emptied: string[] = [];
  groupPaths.forEach((path, i) => {
    const before = groupTexts[i];
    if (![...parseList(before, "members"), ...parseList(before, "owners")].includes(name)) return;
    const after = dropFromGroup(path, before, name);
    if ([...parseList(after, "members"), ...parseList(after, "owners")].includes(name)) throw new IdentityError("invalid", `${path} can't be edited here: fix it in Git first.`);
    groups.push(GROUP_RE.exec(path)![1]);
    if (parseList(before, "members").length > 0 && parseList(after, "members").length === 0) emptied.push(groups.at(-1)!);
    changes.push({ path, before, after });
  });

  const changedPerms = new Map<string, PermFile>();
  perms.forEach((p, i) => {
    const after = dropFromPermissions(p.path, permTexts[i], name);
    const now = parsePermissions(p.dir, p.path, after);
    if (grantsTo(now, name)) throw new IdentityError("invalid", `${p.path} can't be edited here: fix it in Git first.`);
    changedPerms.set(p.path, now);
    changes.push({ path: p.path, before: permTexts[i], after });
  });
  // Repository admins don't see inside a folder that doesn't inherit: one left without anybody
  // holding Full access in its own file, directly or through a group this removal doesn't empty,
  // could never be opened again from GitFacet.
  const gone = (principal: string) => principal === name || (principal.startsWith("@") && emptied.includes(principal.slice(1)));
  for (const p of Object.values(model.perms)) {
    const now = changedPerms.get(p.path) ?? p;
    if (now.folder.inherit) continue;
    const before = p.folder.grants.some((g) => g.role === "admin" && gone(g.principal));
    const after = now.folder.grants.some((g) => g.role === "admin" && !gone(g.principal));
    if (before && !after)
      throw new IdentityError("last_admin", `Nobody else has Full access to ${p.dir || "/"}, which doesn't inherit: give someone else Full access there first.`);
  }

  const folders = perms.map((p) => p.dir);
  const details = [
    ...(groups.length ? [`- groups: ${groups.join(", ")}`] : []),
    ...(folders.length ? [`- access given by name: ${folders.map((f) => f || "/").join(", ")}`] : []),
    ...(services.length ? [`- no longer owns: ${services.join(", ")}`] : []),
  ];
  const [subject, ...rest] = base.message.split("\n\n");
  const message = [subject.replace(` from ${IDENTITIES_PATH}`, " from the repository"), ...(details.length ? [details.join("\n")] : []), ...rest].join("\n\n");
  const files = [...base.files, ...changes.slice(1).map((c) => ({ path: c.path, text: c.after }))];
  const digest = createHash("sha256").update(JSON.stringify([name, changes])).digest("hex");
  return { edit: { files, message }, changes, summary: { name, service, groups, emptied, folders, services }, digest };
}

