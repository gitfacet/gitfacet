import { replicaName } from "./workspace-paths.ts";

/**
 * The two commands to copy for an exposed repository (§4.6). The origin comes from GITACL_PUBLIC_URL.
 * The clone URL names the replica: `<gateway>/<workspace>/gh/<owner>/<repo>.git`.
 */
export function repoCommands(gateway: string, workspaceSlug: string, fullName: string): string[] {
  const url = `${gateway.replace(/\/+$/, "")}/${replicaName(workspaceSlug, fullName)}.git`;
  return [`gfct auth login --url ${url}`, `git clone ${url}`];
}
