import { validSecretName } from "./ci-secret-policy.ts";
import { createHash, createHmac, randomBytes } from "node:crypto";

export type FacetCaller = { iss?: string; sub: string; emails: string[] };
export type FacetSource = { repoPath: string; branch: string; caller: FacetCaller };
export type FacetEntry = { path: string; type: "file" | "dir"; size?: number; sha?: string };
export type FacetDirectorySummary = {
  people: string[];
  services: string[];
  groups: string[];
  hidden_parent_dirs: string[];
};
export type FacetTreeResponse = {
  status: "ok" | "hidden" | "unlisted" | "empty" | "empty_repo";
  me: string | null;
  is_repo_admin: boolean;
  facet_commit: string | null;
  entries: FacetEntry[];
  policy_files: Record<string, string>;
  roles: Record<string, "read" | "write" | "admin">;
  directory_summary: FacetDirectorySummary | null;
  caller_groups?: string[];
};
export type FacetBlobResponse = { facet_commit: string; blob_sha: string; size: number; content_base64: string };
export type FacetBranch = { name: string; facet_commit: string };
export type FacetBranchesResponse = {
  status: "ok" | "empty_repo" | "unlisted" | "empty";
  default_branch: string;
  branches: FacetBranch[];
};
export type CiJobGrant = {
  trigger: string;
  agent: string;
  machine_id: string;
  digest: string;
  scope: string[];
  pushers: string[];
};
export type FacetPolicyResponse = {
  ci_jobs?: Record<string, Record<string, CiJobGrant>>;
  status: "ok" | "unlisted" | "empty_repo";
  upstream_head: string | null;
  default_branch: string;
  entries: FacetEntry[];
  policy_files: Record<string, string>;
};
export type ServiceAccountResponse = { declared: boolean; upstream_head: string | null };
export type GatewayCommitFile = { path: string; text: string | null };
export type GatewayCaller = FacetCaller;

function endpoint(path: string): string {
  const raw = process.env.GITACL_GATEWAY_INTERNAL_URL || process.env.GITACL_GATEWAY_URL || process.env.GITACL_PUBLIC_URL;
  const secret = process.env.INTERNAL_API_SECRET;
  if (!raw || !secret || secret.length < 32) throw new Error("facet gateway is not configured");
  let url: URL;
  try { url = new URL(raw); } catch { throw new Error("facet gateway URL is invalid"); }
  if (url.protocol !== "http:" && url.protocol !== "https:") throw new Error("facet gateway URL is invalid");
  return `${url.origin}${path}`;
}

function signed(path: string, body: string): Record<string, string> {
  const secret = process.env.INTERNAL_API_SECRET;
  if (!secret) throw new Error("facet gateway is not configured");
  const timestamp = Math.floor(Date.now() / 1000);
  const nonce = randomBytes(16).toString("hex");
  const hash = createHash("sha256").update(body).digest("hex");
  const canonical = `POST\n${path}\n${timestamp}\n${nonce}\n${hash}`;
  const signature = createHmac("sha256", secret).update(canonical).digest("hex");
  return { "content-type": "application/json", "x-gitfacet-timestamp": String(timestamp), "x-gitfacet-nonce": nonce, "x-gitfacet-signature": `sha256=${signature}` };
}

async function post<T>(path: string, payload: unknown, fetchImpl: typeof fetch = fetch): Promise<T> {
  const body = JSON.stringify(payload);
  const response = await fetchImpl(endpoint(path), { method: "POST", headers: signed(path, body), body, cache: "no-store" });
  if (!response.ok) {
    const error = new Error(`facet gateway returned ${response.status}`) as Error & { status: number; body?: unknown };
    error.status = response.status;
    const detail = await response.text().catch(() => "");
    try { error.body = JSON.parse(detail); } catch {
      // Only relay a fixed classification, never arbitrary upstream output.
      if (path.startsWith("/internal/repo/") && response.status === 422 && detail.includes("protected branch")) {
        error.message = "The upstream branch is protected by a ruleset.";
      }
    }
    throw error;
  }
  try { return await response.json() as T; } catch { throw new Error("facet gateway returned invalid JSON"); }
}

export function fetchFacetTree(
  request: { repoPath: string; branch: string; caller: FacetCaller; includePolicyTexts?: boolean },
  fetchImpl: typeof fetch = fetch,
): Promise<FacetTreeResponse> {
  return post<FacetTreeResponse>("/internal/facet/tree", {
    repo_path: request.repoPath,
    branch: request.branch,
    caller: request.caller,
    ...(request.includePolicyTexts === undefined ? {} : { include_policy_texts: request.includePolicyTexts }),
  }, fetchImpl);
}

export function fetchFacetBranches(
  request: { repoPath: string; caller: FacetCaller },
  fetchImpl: typeof fetch = fetch,
): Promise<FacetBranchesResponse> {
  return post<FacetBranchesResponse>("/internal/facet/branches", {
    repo_path: request.repoPath,
    caller: request.caller,
  }, fetchImpl);
}

export function fetchFacetBlob(
  request: { repoPath: string; branch: string; caller: FacetCaller; path: string; expectedFacetCommit?: string },
  fetchImpl: typeof fetch = fetch,
): Promise<FacetBlobResponse> {
  const payload = {
    repo_path: request.repoPath,
    branch: request.branch,
    caller: request.caller,
    path: request.path,
    ...(request.expectedFacetCommit === undefined ? {} : { expected_facet_commit: request.expectedFacetCommit }),
  };
  return post<FacetBlobResponse>("/internal/facet/blob", payload, fetchImpl);
}

export function fetchFacetBlobs(
  request: { repoPath: string; branch: string; caller: FacetCaller; paths: string[]; expectedFacetCommit?: string },
  fetchImpl: typeof fetch = fetch,
): Promise<{ facet_commit: string; blobs: Record<string, FacetBlobResponse | null> }> {
  const payload = {
    repo_path: request.repoPath,
    branch: request.branch,
    caller: request.caller,
    paths: request.paths,
    ...(request.expectedFacetCommit === undefined ? {} : { expected_facet_commit: request.expectedFacetCommit }),
  };
  return post("/internal/facet/blobs", payload, fetchImpl);
}

export function comparePulls(repoPath: string, caller: FacetCaller, items: unknown[]) {
  return post<unknown[]>("/internal/facet/pulls", { repo_path: repoPath, caller, items });
}

export function fetchFacetPolicy(
  request: { repoPath: string; branch?: string; caller: FacetCaller; requireCompletePolicy?: boolean; ciPushers?: string[] },
  fetchImpl: typeof fetch = fetch,
): Promise<FacetPolicyResponse> {
  return post("/internal/facet/policy", {
    ...(request.ciPushers ? { ci_pushers: request.ciPushers } : {}),
    ...(request.requireCompletePolicy ? { require_complete_policy: true } : {}),
    repo_path: request.repoPath,
    ...(request.branch ? { branch: request.branch } : {}),
    caller: request.caller,
  }, fetchImpl);
}

// "skip" is opaque: it means the caller cannot make a decision about this
// runner. Only an explicit null permits cleanup as a retired runner.
type RunnerDeclarations = Record<string, string[] | null | "skip">;

/** Validate the entire response before permitting any provider operation. */
export async function fetchRunnerDeclarations(
  request: FacetSource & { workspaceId: string; repoId: string; names: string[] },
  fetchImpl: typeof fetch = fetch,
): Promise<RunnerDeclarations> {
  const { names, workspaceId, repoId, repoPath, branch, caller } = request;
  const { upstream_head, declarations } = await post<{ upstream_head: string; declarations: RunnerDeclarations }>(
    "/internal/facet/policy", { repo_path: repoPath, branch, caller, runner_query: { workspace_id: workspaceId, repo_id: repoId, names } }, fetchImpl,
  );
  if (typeof upstream_head !== "string" || !/^[0-9a-f]{40}$/.test(upstream_head) ||
      !declarations || typeof declarations !== "object" || Array.isArray(declarations) ||
      new Set(names).size !== names.length || Object.keys(declarations).length !== names.length ||
      names.some(name => {
        const value = declarations[name];
        return !Object.hasOwn(declarations, name) || !(value === "skip" || value === null || (Array.isArray(value) && value.every(validSecretName)));
      })) {
    throw new Error("Incomplete CI runner declarations");
  }
  return declarations;
}

export function checkServiceAccount(
  request: { repoPath: string; branch?: string; machineId: string },
  fetchImpl: typeof fetch = fetch,
): Promise<ServiceAccountResponse> {
  return post("/internal/facet/service-account", {
    repo_path: request.repoPath,
    ...(request.branch ? { branch: request.branch } : {}),
    machine_id: request.machineId,
  }, fetchImpl);
}

export function commitRepoViaGateway(
  request: { repoPath: string; branch: string; caller: FacetCaller; expectedUpstreamHead: string; files: GatewayCommitFile[]; message: string; author?: { name: string; email: string } },
  fetchImpl: typeof fetch = fetch,
): Promise<{ sha: string }> {
  return post("/internal/repo/commit", {
    repo_path: request.repoPath,
    branch: request.branch,
    caller: request.caller,
    expected_upstream_head: request.expectedUpstreamHead,
    files: request.files,
    message: request.message,
    ...(request.author ? { author: request.author } : {}),
  }, fetchImpl);
}

export type BootstrapInspectResponse = {
  head: string | null;
  policy_files: Record<string, string>;
  org_files: Record<string, string>;
};

export function bootstrapRepoInspect(
  request: { repoPath: string; branch: string; caller?: GatewayCaller },
  fetchImpl: typeof fetch = fetch,
): Promise<BootstrapInspectResponse> {
  return post("/internal/repo/bootstrap", { operation: "inspect", repo_path: request.repoPath, branch: request.branch, ...(request.caller ? { caller: request.caller } : {}) }, fetchImpl);
}

export function bootstrapRepoCommit(
  request: { operation: "commit" | "join"; repoPath: string; branch: string; expectedUpstreamHead: string | null; files: GatewayCommitFile[]; message: string; author?: { name: string; email: string }; caller?: GatewayCaller },
  fetchImpl: typeof fetch = fetch,
): Promise<{ sha: string }> {
  return post("/internal/repo/bootstrap", {
    operation: request.operation,
    repo_path: request.repoPath,
    branch: request.branch,
    expected_upstream_head: request.expectedUpstreamHead,
    files: request.files,
    message: request.message,
    ...(request.author ? { author: request.author } : {}),
    ...(request.caller ? { caller: request.caller } : {}),
  }, fetchImpl);
}
