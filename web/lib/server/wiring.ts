import "server-only";
import type { RepoTokenDeps } from "@/lib/repo-token";
import { listUserOrgIds } from "./session";
import { getRepoToken } from "./github-token";
import { findRepoForMachine, findRepoForOrgs } from "./store";

export function repoTokenDeps(): RepoTokenDeps {
  return { listUserOrgIds, findRepoForOrgs, findRepoForMachine, getRepoToken };
}
