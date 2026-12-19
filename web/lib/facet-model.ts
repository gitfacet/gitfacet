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

/** Formats a group's summary line without claiming empty or partial membership when its `.org/groups/` file is hidden. */
export function formatGroupSummary(model: RepoModel, principal: string): string {
  if (principal === "@all") return "Everyone signed in to the workspace";
  const name = principal.slice(1);
  const members = model.org.groups[name];
  if (!members) return "Unknown group: no file in .org/groups/";
  const hasGroupFile = model.entries.some(
    (entry) => entry.type === "file" && (entry.path === `.org/groups/${name}.yaml` || entry.path === `.org/groups/${name}.yml`),
  );
  if (!hasGroupFile) return "Group";
  if (members.length === 0) return "Group · no members";
  const shown = members.slice(0, 4).join(", ");
  const more = members.length > 4 ? ` and ${members.length - 4} more` : "";
  return `Group · ${members.length} ${members.length === 1 ? "member" : "members"}: ${shown}${more}`;
}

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
    for (const group of response.directory_summary.groups) {
      if (group !== "@all") {
        const name = group.startsWith("@") ? group.slice(1) : group;
        if (!(name in model.org.groups)) model.org.groups[name] = [];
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
