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
    const error = new Error(`facet gateway returned ${response.status}`) as Error & { status: number };
    error.status = response.status;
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
  return post<FacetBlobResponse>("/internal/facet/blob", payload, fetchImpl).catch(async (error: unknown) => {
    if ((error as { status?: number }).status !== 409 || request.expectedFacetCommit === undefined) throw error;
    const current = await fetchFacetTree({ repoPath: request.repoPath, branch: request.branch, caller: request.caller }, fetchImpl);
    if (current.status !== "ok" || !current.facet_commit) throw error;
    return post<FacetBlobResponse>("/internal/facet/blob", { ...payload, expected_facet_commit: current.facet_commit }, fetchImpl);
  });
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
  return post("/internal/facet/blobs", payload, fetchImpl).catch(async (error: unknown) => {
    if ((error as { status?: number }).status !== 409 || request.expectedFacetCommit === undefined) throw error;
    const current = await fetchFacetTree({ repoPath: request.repoPath, branch: request.branch, caller: request.caller }, fetchImpl);
    if (current.status !== "ok" || !current.facet_commit) throw error;
    return post("/internal/facet/blobs", { ...payload, expected_facet_commit: current.facet_commit }, fetchImpl);
  });
}

export function comparePulls(repoPath: string, caller: FacetCaller, items: unknown[]) {
  return post<unknown[]>("/internal/facet/pulls", { repo_path: repoPath, caller, items });
}
