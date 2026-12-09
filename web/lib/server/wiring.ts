import "server-only";
import type { RepoTokenDeps } from "@/lib/repo-token";
import { listUserOrgIds } from "./clerk";
import { getRepoToken } from "./github-token";
import { findRepoForOrgs } from "./store";

export function repoTokenDeps(): RepoTokenDeps {
  return { listUserOrgIds, findRepoForOrgs, getRepoToken };
}
