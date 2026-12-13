import "server-only";
import { cache } from "react";
import { directoryName, type RepoModel } from "@/lib/acl";
import { loadRepo, rawText, type RepoSource } from "@/lib/github";
import { visibleTree, type ReaderNode } from "@/lib/reader";
import type { RepoRecord } from "@/lib/store";
import { isValidRepo } from "@/lib/repo-token";
import { currentIdentity } from "./clerk";
import { githubApiUrl } from "./env";
import { tokens } from "./github-token";
import { findOrgRepo } from "./repo-access";
import { workspaceAccess, workspaceMembership } from "./workspace";

export type ReaderContext =
  | { kind: "none" }
  | { kind: "switch"; orgId: string; name: string }
  | { kind: "disabled"; workspace: { slug: string; name: string }; record: RepoRecord }
  | { kind: "error"; workspace: { slug: string; name: string }; record: RepoRecord }
  | {
      kind: "ok";
      workspace: { slug: string; name: string };
      record: RepoRecord;
      source: RepoSource;
      sha: string;
      model: RepoModel;
      /** Name of the signed-in person in `.org/users.yaml`, or `null` if they aren't in it (no rights). */
      me: string | null;
      tree: ReaderNode;
    };

/**
 * Everything the reader needs, once per request (shared by its layout and page). The tree only
 * holds what the signed-in person may see: their rights come from `.permissions`, not from their
 * workspace role, exactly like a clone through the gateway.
 */
export const readerContext = cache(async (slug: string, owner: string, repo: string): Promise<ReaderContext> => {
  const fullName = `${owner}/${repo}`.toLowerCase();
  if (!isValidRepo(fullName)) return { kind: "none" };
  const access = await workspaceAccess(slug);
  if (access.kind === "none") return { kind: "none" };
  if (access.kind === "switch") return { kind: "switch", orgId: access.workspace.clerkOrgId, name: access.workspace.name };
  const record = await findOrgRepo(access.orgId, fullName);
  if (!record) return { kind: "none" };
  const workspace = { slug: access.workspace.slug, name: access.workspace.name };
  if (!record.enabled) return { kind: "disabled", workspace, record };
  try {
    const identity = await currentIdentity();
    if (!identity) return { kind: "none" };
    return readerContextCore(identity, slug, fullName, access.workspace, record);
  } catch (err) {
    console.error("reader:", (err as Error).message);
    return { kind: "error", workspace, record };
  }
});

/** Session-free reader core. The browser-session wrapper above delegates here. */
export async function readerContextCore(
  identity: { sub: string; emails: string[] },
  slug: string,
  repoFullName: string,
  knownWorkspace?: { slug: string; name: string },
  knownRecord?: RepoRecord,
): Promise<ReaderContext> {
  if (!isValidRepo(repoFullName)) return { kind: "none" };
  const membership = knownWorkspace && knownRecord ? null : await workspaceMembership(identity.sub, slug);
  const workspace = knownWorkspace ?? (membership ? { slug: membership.slug, name: membership.name } : null);
  if (!workspace) return { kind: "none" };
  const record = knownRecord ?? (membership ? await findOrgRepo(membership.clerkOrgId, repoFullName) : null);
  if (!record) return { kind: "none" };
  if (!record.enabled) return { kind: "disabled", workspace, record };
  try {
    const token = await tokens().readToken(record);
    const [o, n] = record.githubRepo.split("/");
    const source: RepoSource = { apiUrl: githubApiUrl(), owner: o, name: n, branch: record.defaultBranch, token };
    const { sha, model } = await loadRepo(source);
    const me = directoryName(model.org, identity.sub, identity.emails);
    return { kind: "ok", workspace, record, source, sha, model, me, tree: visibleTree(model, me ?? "") };
  } catch (err) {
    console.error("reader:", (err as Error).message);
    return { kind: "error", workspace, record };
  }
}

const MAX_TEXT = 512 * 1024;

/** Contents of a file the caller already checked the person may read (truncated past 512 KiB). */
export async function readFile(source: RepoSource, sha: string, path: string): Promise<{ text: string; truncated: boolean }> {
  const text = await rawText(source, sha, path);
  return text.length > MAX_TEXT ? { text: text.slice(0, MAX_TEXT), truncated: true } : { text, truncated: false };
}
