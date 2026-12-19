import "server-only";
import { withGroupsFolder } from "@/lib/groups";
import { cache } from "react";
import { fetchFacetBlob, fetchFacetTree, type FacetSource as GatewayFacetSource } from "@/lib/gateway-facet";
import { buildModel } from "@/lib/model";
import { resolveReaderCore, treeFromEntries, type ReaderCoreContext } from "@/lib/reader";
import { readableRepos } from "@/lib/member-home";
import type { RepoRecord } from "@/lib/store";
import { isValidRepo } from "@/lib/repo-token";
import { currentIdentity } from "./session";
import { issuerUrl } from "./auth";
import { findOrgManagedRepo, findOrgRepo } from "./repo-access";
import { repoPublicId } from "../workspace-paths";
import { store } from "./store";
import { workspaceAccess } from "./workspace";

export type FacetSource = GatewayFacetSource;
export type ReaderContext =
  | ReaderCoreContext<FacetSource>
  | { kind: "switch"; orgId: string; name: string };

export const managedReaderContext = cache(async (slug: string, repoSlug: string): Promise<ReaderContext> => {
  const access = await workspaceAccess(slug);
  if (access.kind === "none") return { kind: "none" };
  if (access.kind === "switch") return { kind: "switch", orgId: access.workspace.orgId, name: access.workspace.name };
  const record = await findOrgManagedRepo(access.orgId, repoSlug);
  if (!record || record.provisioningState !== "ready") return { kind: "none" };
  const workspace = { slug: access.workspace.slug, name: access.workspace.name };
  if (!record.enabled) return { kind: "disabled", workspace, record };
  try {
    const identity = await currentIdentity();
    if (!identity) return { kind: "none" };
    return readerContextCore(identity, workspace.slug, repoPublicId(workspace.slug, record), { workspace, record });
  } catch (err) {
      console.error("reader: unavailable");
    return { kind: "error", workspace, record };
  }
});

/**
 * Everything the reader needs, once per request (shared by its layout and page). The tree only
 * holds what the signed-in person may see: their rights come from `.permissions`, not from their
 * workspace role, exactly like a clone through the gateway.
 */
export const readerContext = cache(
  async (slug: string, owner: string, repo: string): Promise<ReaderContext> => {
    const fullName = `${owner}/${repo}`.toLowerCase();
    if (!isValidRepo(fullName)) return { kind: "none" };
    const access = await workspaceAccess(slug);
    if (access.kind === "none") return { kind: "none" };
    if (access.kind === "switch")
      return {
        kind: "switch",
        orgId: access.workspace.orgId,
        name: access.workspace.name,
      };
    const record = await findOrgRepo(access.orgId, fullName);
    if (!record) return { kind: "none" };
    const workspace = {
      slug: access.workspace.slug,
      name: access.workspace.name,
    };
    if (!record.enabled) return { kind: "disabled", workspace, record };
    try {
      const identity = await currentIdentity();
      if (!identity) return { kind: "none" };
      return readerContextCore(identity, slug, fullName, { workspace, record });
    } catch (err) {
      console.error("reader: unavailable");
      return { kind: "error", workspace, record };
    }
  },
);

/**
 * The workspace's repositories in which the signed-in person can read at least one page, by their
 * own `.permissions` rights (the same resolution as the reader itself). Once per request.
 */
export const myReadableRepos = cache(
  async (workspace: {
    id: string;
    slug: string;
    name: string;
  }): Promise<RepoRecord[]> => {
    const identity = await currentIdentity();
    if (!identity) return [];
    const records = await store.listWorkspaceRepos(workspace.id);
    return readableRepos(records.filter((r) => !(r.storageProvider === "managed_github" && r.provisioningState !== "ready")), async (record) => {
      const ctx = await readerContextCore(
        identity,
        workspace.slug,
        repoPublicId(workspace.slug, record),
        { workspace, record },
      );
      return (
        ctx.kind === "ok" &&
        ctx.me !== null &&
        (ctx.tree.children?.length ?? 0) > 0
      );
    });
  },
);

/** Session-free reader core. The browser-session wrapper above delegates here. */
export async function readerContextCore(
  identity: { sub: string; emails: string[]; iss?: string },
  slug: string,
  repoFullName: string,
  verified: { workspace: { slug: string; name: string }; record: RepoRecord },
): Promise<ReaderCoreContext<FacetSource>> {
  const ctx = await resolveReaderCore({ ...identity, iss: identity.iss ?? issuerUrl() }, slug, repoFullName, verified, {
    buildSource: (record) => buildSource(record, { ...identity, iss: identity.iss ?? issuerUrl() }, slug),
    loadRepo: loadFacetRepo,
    onError: () => console.error("reader: unavailable"),
  });
  // The browser reader always offers .org/groups, to create the first group from there.
  return ctx.kind === "ok" ? { ...ctx, tree: withGroupsFolder(ctx.tree) } : ctx;
}

async function buildSource(record: RepoRecord, identity: { sub: string; emails: string[]; iss?: string }, slug: string): Promise<FacetSource> {
  const repoPath = record.storageProvider === "managed_github"
    ? `${slug}/${record.repoSlug ?? "workspace"}`
    : `${slug}/gh/${record.githubRepo}`;
  return { repoPath, branch: record.defaultBranch, caller: identity };
}

/** Whether a repository that couldn't be read simply has no commits yet. */
export async function isEmptyRecord(record: RepoRecord): Promise<boolean> {
  return false;
}

const MAX_TEXT = 512 * 1024;

/** Contents of a file the caller already checked the person may read (truncated past 512 KiB). */
export async function readFile(
  source: FacetSource,
  sha: string,
  path: string,
): Promise<{ text: string; truncated: boolean }> {
  void sha;
  const blob = await fetchFacetBlob({ ...source, path });
  const text = Buffer.from(blob.content_base64, "base64").toString("utf8");
  return text.length > MAX_TEXT
    ? { text: text.slice(0, MAX_TEXT), truncated: true }
    : { text, truncated: false };
}

async function loadFacetRepo(source: FacetSource): Promise<{ sha: string; model: import("@/lib/acl").RepoModel; me: string | null; tree: import("@/lib/reader").ReaderNode; facetRoles: Record<string, string>; isRepoAdmin: boolean; emptyRepo?: boolean }> {
  const response = await fetchFacetTree({ ...source, includePolicyTexts: true });
  if (response.status === "empty_repo") {
    return { emptyRepo: true, sha: "", model: { entries: [], perms: {}, org: { admins: [], groups: {} } }, me: null, tree: treeFromEntries([]), facetRoles: {}, isRepoAdmin: false };
  }
  if (response.status !== "ok" || !response.facet_commit) throw new Error(`facet ${response.status}`);
  const entries = response.entries.map((entry) => ({ path: entry.path, type: entry.type, ...(entry.size === undefined ? {} : { size: entry.size }), ...(entry.sha ? { sha: entry.sha } : {}) }));
  const model = await buildModel(entries, async (path) => response.policy_files[path] ?? "");
  if (response.is_repo_admin && response.me && !model.org.admins.includes(response.me)) model.org.admins.push(response.me);
  if (response.directory_summary) {
    const parsedDirectory = model.org.directory ?? [];
    const parsedByName = new Map(parsedDirectory.map((entry) => [entry.name, entry]));
    for (const name of response.directory_summary.people) {
      if (!parsedByName.has(name)) parsedByName.set(name, { name, type: "user" });
    }
    for (const name of response.directory_summary.services) {
      if (!parsedByName.has(name)) parsedByName.set(name, { name, type: "service" });
    }
    model.org.directory = [...parsedByName.values()];
    for (const group of response.directory_summary.groups) {
      if (group !== "@all") {
        const name = group.slice(1);
        if (!(name in model.org.groups)) model.org.groups[name] = [];
      }
    }
  }
  return { sha: response.facet_commit, model, me: response.me, tree: treeFromEntries(model.entries), facetRoles: response.roles, isRepoAdmin: response.is_repo_admin };
}
