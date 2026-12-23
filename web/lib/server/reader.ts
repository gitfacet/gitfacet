import "server-only";
import { withGroupsFolder } from "@/lib/groups";
import { cache } from "react";
import { fetchFacetBlob, fetchFacetBranches, fetchFacetTree, type FacetBranch, type FacetSource as GatewayFacetSource } from "@/lib/gateway-facet";
import { pageNode, resolveReaderCore, type ReaderCoreContext } from "@/lib/reader";
import { MAX_EDIT_BYTES } from "@/lib/file-edit";
import type { OwnFile } from "@/lib/file-save";
import { buildFacetRepoFromTree } from "@/lib/facet-model";
import { resolveTeamDirectory, type TeamDirectory } from "@/lib/team-directory";
import { readableRepos } from "@/lib/member-home";
import type { RepoRecord } from "@/lib/store";
import { isValidRepo } from "@/lib/repo-token";
import { cookies } from "next/headers";
import { contextAs, viewAsState, VIEW_AS_COOKIE, type OkContext, type ViewAs } from "@/lib/view-as";
import { currentIdentity, currentSession } from "./session";
import { issuerUrl } from "./auth";
import { findOrgManagedRepo, findOrgRepo } from "./repo-access";
import { repoPublicId } from "../workspace-paths";
import { store } from "./store";
import { workspaceAccess } from "./workspace";

export type FacetSource = GatewayFacetSource;
export type ReaderContext =
  | ReaderCoreContext<FacetSource>
  | { kind: "switch"; orgId: string; name: string };

export const managedReaderContext = cache(async (slug: string, repoSlug: string, branch?: string): Promise<ReaderContext> => {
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
    return readerContextCore(identity, workspace.slug, repoPublicId(workspace.slug, record), { workspace, record }, branch);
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
  async (slug: string, owner: string, repo: string, branch?: string): Promise<ReaderContext> => {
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
      return readerContextCore(identity, slug, fullName, { workspace, record }, branch);
    } catch (err) {
      console.error("reader: unavailable");
      return { kind: "error", workspace, record };
    }
  },
);

/**
 * The context the reader pages show: the caller's own, or the part of it that the person a workspace
 * admin chose to "view as" can read too. `onDefault` loads the caller's context on the default
 * branch, whose `.permissions` govern every branch.
 */
export async function readerView(
  caller: OkContext<FacetSource>,
  onDefault: () => Promise<ReaderContext>,
): Promise<{ ctx: OkContext<FacetSource>; viewAs: ViewAs | null }> {
  if ((await currentSession())?.orgRole !== "org:admin") return { ctx: caller, viewAs: null };
  const policy = caller.branch === caller.record.defaultBranch ? caller : await onDefault();
  // Never fall back to the admin's own view here: the page would claim to be someone else's.
  if (policy.kind !== "ok") throw new Error("reader: default branch unavailable");
  const viewAs = viewAsState(policy, true, (await cookies()).get(VIEW_AS_COOKIE)?.value);
  if (!viewAs?.current) return { ctx: caller, viewAs };
  const ctx = contextAs(caller, policy, viewAs.current);
  return { ctx: { ...ctx, tree: withGroupsFolder(ctx.tree) }, viewAs };
}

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
  branch?: string,
  options?: { includeBranches?: boolean },
): Promise<ReaderCoreContext<FacetSource>> {
  const caller = { ...identity, iss: identity.iss ?? issuerUrl() };
  const defaultBranch = verified.record.defaultBranch;
  const selectedBranch = branch || defaultBranch;
  const needBranches = Boolean(options?.includeBranches) || selectedBranch !== defaultBranch;
  let branches: FacetBranch[] = [{ name: defaultBranch, facet_commit: "" }];
  if (needBranches) {
    try {
      const source = await buildSource(verified.record, caller, slug, defaultBranch);
      const response = await fetchFacetBranches({ repoPath: source.repoPath, caller: source.caller });
      const visible = Array.isArray(response.branches)
        ? response.branches.filter((item): item is FacetBranch => typeof item?.name === "string" && typeof item?.facet_commit === "string")
        : [];
      if (response.status === "ok" && visible.some((item) => item.name === defaultBranch)) branches = visible;
      else if (response.status === "ok" && visible.length) branches = [{ name: defaultBranch, facet_commit: "" }, ...visible];
    } catch {
      // Older gateways do not have the branches endpoint yet. The default branch remains usable.
    }
  }
  if (selectedBranch !== defaultBranch && !branches.some((item) => item.name === selectedBranch)) return { kind: "none" };
  const ctx = await resolveReaderCore({ ...identity, iss: identity.iss ?? issuerUrl() }, slug, repoFullName, verified, {
    buildSource: (record, selected) => buildSource(record, caller, slug, selected ?? selectedBranch),
    loadRepo: loadFacetRepo,
    onError: () => console.error("reader: unavailable"),
  }, selectedBranch, branches);
  // The browser reader always offers .org/groups, to create the first group from there.
  return ctx.kind === "ok" ? { ...ctx, tree: withGroupsFolder(ctx.tree), branches } : ctx;
}

async function buildSource(record: RepoRecord, identity: { sub: string; emails: string[]; iss?: string }, slug: string, branch = record.defaultBranch): Promise<FacetSource> {
  const repoPath = record.storageProvider === "managed_github"
    ? `${slug}/${record.repoSlug ?? "workspace"}`
    : `${slug}/gh/${record.githubRepo}`;
  return { repoPath, branch, caller: identity };
}

const MAX_TEXT = 512 * 1024;

/** Contents of a file the caller already checked the person may read (truncated past 512 KiB). */
export async function readFile(
  source: FacetSource,
  sha: string,
  path: string,
): Promise<{ text: string; truncated: boolean }> {
  void sha;
  const blob = await fetchFacetBlob({ ...source, path, expectedFacetCommit: sha });
  const text = Buffer.from(blob.content_base64, "base64").toString("utf8");
  return text.length > MAX_TEXT
    ? { text: text.slice(0, MAX_TEXT), truncated: true }
    : { text, truncated: false };
}

/** Bytes of a file the caller already checked the person may read. */
export async function readBytes(source: FacetSource, sha: string, path: string): Promise<Uint8Array<ArrayBuffer>> {
  const blob = await fetchFacetBlob({ ...source, path, expectedFacetCommit: sha });
  return new Uint8Array(Buffer.from(blob.content_base64, "base64"));
}

/** A file to edit, exactly as stored, or `null` when the person `ctx` stands for can't read it. */
export async function readOwnFile(ctx: OkContext<FacetSource>, path: string): Promise<OwnFile | null> {
  if (!ctx.me || pageNode(ctx.tree, ctx.model, ctx.me, path, ctx.facetRoles)?.type !== "file") return null;
  const file = { me: ctx.me, role: ctx.facetRoles?.[path] };
  const size = ctx.model.entries.find((e) => e.path === path)?.size ?? 0;
  if (size > MAX_EDIT_BYTES) return { ...file, blobSha: "", bytes: null };
  const blob = await fetchFacetBlob({ ...ctx.source, path, expectedFacetCommit: ctx.sha });
  return { ...file, blobSha: blob.blob_sha, bytes: Buffer.from(blob.content_base64, "base64") };
}

/** `readOwnFile` on the latest commit of the default branch, with the rights of `identity` only. */
export async function loadOwnFile(
  identity: { sub: string; emails: string[]; iss?: string },
  workspace: { slug: string; name: string },
  record: RepoRecord,
  path: string,
): Promise<OwnFile | null> {
  for (let attempt = 1; ; attempt++) {
    const ctx = await readerContextCore(identity, workspace.slug, repoPublicId(workspace.slug, record), { workspace, record });
    if (ctx.kind === "error") throw new Error("reader: unavailable");
    if (ctx.kind !== "ok") return null;
    try {
      return await readOwnFile(ctx, path);
    } catch (err) {
      const status = (err as { status?: number }).status;
      if (status === 404) return null;
      // Someone pushed between the two reads.
      if (status !== 409 || attempt === 3) throw err;
    }
  }
}

/** Read the team directory only through the signed-in caller's facet. */
export async function readTeamDirectory(
  repo: RepoRecord,
  workspaceSlug: string,
): Promise<TeamDirectory> {
  const caller = await currentIdentity();
  if (!caller) return { kind: "hidden" };
  const ctx = await readerContextCore(
    caller,
    workspaceSlug,
    repoPublicId(workspaceSlug, repo),
    { workspace: { slug: workspaceSlug, name: workspaceSlug }, record: repo },
  );
  return teamDirectoryOf(ctx);
}

/** The directory behind a reader context already loaded for the caller, with their own rights. */
export function teamDirectoryOf(ctx: ReaderCoreContext<FacetSource>): Promise<TeamDirectory> {
  return resolveTeamDirectory(
    ctx,
    async (_, path) => {
      if (ctx.kind !== "ok") throw new Error("Team directory requires a readable facet");
      return fetchFacetBlob({ ...ctx.source, path });
    },
    (key) => store.ownsServiceAccount(key),
  );
}

async function loadFacetRepo(source: FacetSource): Promise<Awaited<ReturnType<typeof buildFacetRepoFromTree>>> {
  const response = await fetchFacetTree({ ...source, includePolicyTexts: true });
  return buildFacetRepoFromTree(response);
}
