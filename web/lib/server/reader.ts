import "server-only";
import { withGroupsFolder } from "@/lib/groups";
import { cache } from "react";
import { isEmptyRepo, loadRepo, rawText, type RepoSource } from "@/lib/github";
import { resolveReaderCore, type ReaderCoreContext } from "@/lib/reader";
import { readableRepos } from "@/lib/member-home";
import type { RepoRecord } from "@/lib/store";
import { isValidRepo } from "@/lib/repo-token";
import { currentIdentity } from "./session";
import { issuerUrl } from "./auth";
import { githubApiUrl } from "./env";
import { readTokenForRepo } from "./github-token";
import { findOrgManagedRepo, findOrgRepo } from "./repo-access";
import { repoPublicId } from "../workspace-paths";
import { store } from "./store";
import { workspaceAccess } from "./workspace";

export type ReaderContext =
  | ReaderCoreContext<RepoSource>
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
): Promise<ReaderCoreContext<RepoSource>> {
  const ctx = await resolveReaderCore({ ...identity, iss: identity.iss ?? issuerUrl() }, slug, repoFullName, verified, {
    buildSource,
    loadRepo,
    onError: () => console.error("reader: unavailable"),
  });
  // The browser reader always offers .org/groups, to create the first group from there.
  return ctx.kind === "ok" ? { ...ctx, tree: withGroupsFolder(ctx.tree) } : ctx;
}

async function buildSource(record: RepoRecord): Promise<RepoSource> {
  const token = await readTokenForRepo(record);
  const [o, n] = record.githubRepo.split("/", 2);
  return {
    apiUrl: githubApiUrl(),
    owner: o,
    name: n,
    branch: record.defaultBranch,
    token,
  };
}

/** Whether a repository that couldn't be read simply has no commits yet. */
export async function isEmptyRecord(record: RepoRecord): Promise<boolean> {
  try {
    return await isEmptyRepo(await buildSource(record));
  } catch {
    return false;
  }
}

const MAX_TEXT = 512 * 1024;

/** Contents of a file the caller already checked the person may read (truncated past 512 KiB). */
export async function readFile(
  source: RepoSource,
  sha: string,
  path: string,
): Promise<{ text: string; truncated: boolean }> {
  const text = await rawText(source, sha, path);
  return text.length > MAX_TEXT
    ? { text: text.slice(0, MAX_TEXT), truncated: true }
    : { text, truncated: false };
}
