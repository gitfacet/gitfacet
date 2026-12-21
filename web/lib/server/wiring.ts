import "server-only";
import type { RepoAccessDeps, RepoTokenDeps } from "@/lib/repo-token";
import { listUserOrgIds } from "./session";
import { getRepoToken } from "./github-token";
import { findRepoForMachine, findRepoForOrgs } from "./store";

export function repoAccessDeps(): RepoAccessDeps {
  return { listUserOrgIds, findRepoForOrgs, findRepoForMachine };
}

export function repoTokenDeps(): RepoTokenDeps {
  return { ...repoAccessDeps(), getRepoToken };
}
