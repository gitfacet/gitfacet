import { buildModel } from "./model.ts";
import { treeFromEntries, type ReaderNode } from "./reader.ts";
import type { RepoModel } from "./acl.ts";
import type { FacetTreeResponse } from "./gateway-facet.ts";

export type FacetRepo = {
  sha: string;
  model: RepoModel;
  me: string | null;
  tree: ReaderNode;
  facetRoles: Record<string, string>;
  isRepoAdmin: boolean;
  hiddenParentDirs: string[];
  emptyRepo?: boolean;
};

const emptyModel = (): RepoModel => ({ entries: [], perms: {}, org: { admins: [], groups: {} } });

/** Converts the gateway's caller-scoped facet response into the model shared by the reader and MCP. */
export async function buildFacetRepoFromTree(response: FacetTreeResponse): Promise<FacetRepo> {
  const emptyTree = treeFromEntries([]);
  const base = {
    sha: "",
    model: emptyModel(),
    me: null,
    tree: emptyTree,
    facetRoles: {},
    isRepoAdmin: false,
    hiddenParentDirs: [],
  } satisfies FacetRepo;
  if (response.status === "empty_repo") return { ...base, emptyRepo: true };
  if (response.status === "unlisted" || response.status === "hidden") return base;
  if (response.status === "empty") return { ...base, me: response.me };

  const entries = response.entries.map((entry) => ({
    path: entry.path,
    type: entry.type,
    ...(entry.size === undefined ? {} : { size: entry.size }),
    ...(entry.sha ? { sha: entry.sha } : {}),
  }));
  const model = await buildModel(entries, async (path) => response.policy_files[path] ?? "");
  if (response.is_repo_admin && response.me && !model.org.admins.includes(response.me)) {
    model.org.admins.push(response.me);
  }
  if (response.me) {
    for (const group of response.caller_groups ?? []) {
      if (!(group in model.org.groups)) model.org.groups[group] = [response.me];
    }
  }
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
    const groupMembers = response.directory_summary.group_members ?? {};
    for (const group of response.directory_summary.groups) {
      if (group !== "@all") {
        const name = group.startsWith("@") ? group.slice(1) : group;
        if (name in groupMembers && (!(name in model.org.groups) || model.org.groups[name].length <= 1)) {
          const existing = model.org.groups[name];
          const fromCallerOnly = existing?.length === 1 && response.me !== null && existing[0] === response.me;
          if (!existing || fromCallerOnly) model.org.groups[name] = [...groupMembers[name]];
        } else if (!(name in model.org.groups)) {
          model.org.groups[name] = [];
        }
      }
    }
  }
  return {
    sha: response.facet_commit ?? "",
    model,
    me: response.me,
    tree: treeFromEntries(model.entries),
    facetRoles: response.roles,
    isRepoAdmin: response.is_repo_admin,
    hiddenParentDirs: response.directory_summary?.hidden_parent_dirs ?? [],
  };
}
