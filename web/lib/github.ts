// Reading a GitHub repository for the web app (server only).
// The repository, branch, and a read-only installation token (`contents: read`) are provided
// by the caller, after verifying that the repository belongs to the active organization.
// The model is cached in memory per (repo, commit): a commit is immutable.
import type { Entry, RepoModel } from "./acl.ts";
import { isDirectoryPath } from "./identities.ts";
import { buildModel, UnreadableModelError } from "./model.ts";

export type RepoSource = { apiUrl: string; owner: string; name: string; branch: string; token: string };

const MODEL_CACHE_MAX = 50;
const models = new Map<string, RepoModel>();

const headers = (token: string, accept = "application/vnd.github+json"): HeadersInit => ({
  Accept: accept,
  "X-GitHub-Api-Version": "2022-11-28",
  "User-Agent": "gitfacet-web",
  Authorization: /^Bearer\s/i.test(token) || /^token\s/i.test(token) ? token : `token ${token}`,
});

const base = (s: RepoSource) =>
  `${s.apiUrl.replace(/\/+$/, "")}/repos/${encodeURIComponent(s.owner)}/${encodeURIComponent(s.name)}`;

/** GitHub answered a read with an error. `status` is its HTTP status: 404 is a missing repository, branch or file. */
export class GitHubReadError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = "GitHubReadError";
    this.status = status;
  }
}

export async function headSha(s: RepoSource): Promise<string> {
  const res = await fetch(`${base(s)}/commits/${encodeURIComponent(s.branch)}`, {
    headers: headers(s.token, "application/vnd.github.sha"),
    cache: "no-store",
  });
  if (!res.ok) throw new GitHubReadError(res.status, `Unable to read branch ${s.branch} (${res.status})`);
  const sha = (await res.text()).trim();
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error("Unexpected response from GitHub");
  return sha;
}

/** Reads a branch head, returning null only for an empty/uninitialized repository. */
export async function tryHeadSha(s: RepoSource): Promise<string | null> {
  let res: Response;
  try {
    res = await fetch(`${base(s)}/commits/${encodeURIComponent(s.branch)}`, {
      headers: headers(s.token, "application/vnd.github.sha"),
      cache: "no-store",
    });
  } catch (err) {
    throw new GitHubWriteError(0, `GitHub unreachable: ${(err as Error).message}`);
  }
  if (res.status === 409) return null;
  if (!res.ok) {
    const body = (await res.json().catch(() => ({}))) as { message?: string };
    const message = typeof body.message === "string" ? body.message : "";
    if (res.status === 404 || (res.status === 422 && /no commit found/i.test(message))) {
      throw new GitHubWriteError(404, message || `Branch ${s.branch} not found`);
    }
    throw new GitHubWriteError(res.status, message || `Unable to read branch ${s.branch} (${res.status})`);
  }
  const sha = (await res.text()).trim();
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error("Unexpected response from GitHub");
  return sha;
}

/** No commit yet. False when GitHub can't tell. */
export const isEmptyRepo = (s: RepoSource): Promise<boolean> => tryHeadSha(s).then((sha) => sha === null, () => false);

async function tree(s: RepoSource, sha: string): Promise<Entry[]> {
  const res = await fetch(`${base(s)}/git/trees/${sha}?recursive=1`, { headers: headers(s.token), cache: "no-store" });
  if (!res.ok) throw new GitHubReadError(res.status, `GitHub API error: ${res.status}`);
  const body = (await res.json()) as { truncated: boolean; tree: { path: string; type: string; size?: number; sha?: string }[] };
  if (body.truncated) throw new UnreadableModelError("Tree truncated by GitHub (> 100,000 entries): subtree traversal not implemented");
  return body.tree
    .filter((t) => t.type === "blob" || t.type === "tree")
    .map((t) => ({ path: t.path, type: t.type === "tree" ? "dir" : "file", ...(t.size === undefined ? {} : { size: t.size }), ...(t.sha ? { sha: t.sha } : {}) }));
}

/** Raw contents of a file at commit `sha`. */
export async function rawText(s: RepoSource, sha: string, path: string): Promise<string> {
  const encoded = path.split("/").map(encodeURIComponent).join("/");
  const res = await fetch(`${base(s)}/contents/${encoded}?ref=${sha}`, {
    headers: headers(s.token, "application/vnd.github.raw+json"),
    cache: "no-store",
  });
  if (!res.ok) throw new GitHubReadError(res.status, `Unable to read ${path} (${res.status})`);
  return res.text();
}

/** Raw contents at a commit, returning null only when the path does not exist. */
export async function tryRawText(s: RepoSource, sha: string, path: string): Promise<string | null> {
  const encoded = path.split("/").map(encodeURIComponent).join("/");
  const res = await fetch(`${base(s)}/contents/${encoded}?ref=${sha}`, {
    headers: headers(s.token, "application/vnd.github.raw+json"),
    cache: "no-store",
  });
  if (res.status === 404) return null;
  if (!res.ok) throw new GitHubReadError(res.status, `Unable to read ${path} (${res.status})`);
  return res.text();
}

/** Reads a blob by its immutable SHA. GitHub returns base64 for this endpoint. */
export async function rawBlobText(s: RepoSource, blobSha: string): Promise<string> {
  const res = await fetch(`${base(s)}/git/blobs/${encodeURIComponent(blobSha)}`, {
    headers: headers(s.token),
    cache: "no-store",
  });
  if (!res.ok) throw new Error(`Unable to read blob (${res.status})`);
  const body = (await res.json()) as { encoding?: string; content?: string };
  if (body.encoding !== "base64" || typeof body.content !== "string") throw new Error("Unexpected blob response from GitHub");
  return Buffer.from(body.content.replace(/\s+/g, ""), "base64").toString("utf8");
}

export async function loadRepo(s: RepoSource): Promise<{ sha: string; model: RepoModel }> {
  const sha = await headSha(s);
  const key = `${s.owner}/${s.name}@${sha}`;
  let model = models.get(key);
  if (!model) {
    model = await buildModel(await tree(s, sha), (p) => rawText(s, sha, p));
    models.set(key, model);
    while (models.size > MODEL_CACHE_MAX) models.delete(models.keys().next().value as string);
  }
  return { sha, model };
}

/** Reads all `.permissions` and `.org/groups/*.ya?ml` files at a specific commit `sha`. */
export async function loadAclFilesAt(
  s: RepoSource,
  sha: string,
): Promise<{ permFiles: { path: string; text: string }[]; groupFiles: { path: string; text: string }[] }> {
  const files = (await tree(s, sha)).filter((e) => e.type === "file").map((e) => e.path);
  const permPaths = files.filter((p) => p === ".permissions" || p.endsWith("/.permissions"));
  const groupPaths = files.filter((p) => /^\.org\/groups\/[^/]+\.ya?ml$/.test(p));
  const [permTexts, groupTexts] = await Promise.all([
    Promise.all(permPaths.map((p) => rawText(s, sha, p))),
    Promise.all(groupPaths.map((p) => rawText(s, sha, p))),
  ]);
  return {
    permFiles: permPaths.map((path, i) => ({ path, text: permTexts[i] })),
    groupFiles: groupPaths.map((path, i) => ({ path, text: groupTexts[i] })),
  };
}

/** GitHub refused or failed a write; `status` is 0 when GitHub couldn't be reached. */
export class GitHubWriteError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = "GitHubWriteError";
    this.status = status;
  }
}

async function gh<T>(s: RepoSource, path: string, init: { method: string; body?: unknown }): Promise<T> {
  let res: Response;
  try {
    res = await fetch(`${base(s)}${path}`, {
      method: init.method,
      headers: { ...headers(s.token), "Content-Type": "application/json" },
      cache: "no-store",
      body: init.body === undefined ? undefined : JSON.stringify(init.body),
    });
  } catch (err) {
    throw new GitHubWriteError(0, `GitHub unreachable: ${(err as Error).message}`);
  }
  const body = (await res.json().catch(() => ({}))) as T & { message?: string };
  if (!res.ok) throw new GitHubWriteError(res.status, body.message ?? `GitHub answered ${res.status}`);
  return body;
}

/** GraphQL endpoint for the REST base: api.github.com/graphql, or <host>/api/graphql on GitHub Enterprise Server. */
function graphqlUrl(apiUrl: string) {
  const api = apiUrl.replace(/\/+$/, "");
  return /\/api\/v3$/.test(api) ? api.replace(/\/v3$/, "/graphql") : `${api}/graphql`;
}

/**
 * Creates (without moving any branch) a commit whose only parent is `parent` and which sets `path` to
 * `text`. The commit is built on the exact state whose rights were checked.
 */
export async function createCommit(
  s: RepoSource,
  parent: string,
  file: { path: string; text: string; message: string; author?: { name: string; email: string } },
): Promise<{ sha: string; nodeId: string }> {
  return createCommitFiles(s, parent, { files: [{ path: file.path, text: file.text }], message: file.message, author: file.author });
}

/** Like `createCommit`, for several files at once; `text: null` deletes the file. */
export async function createCommitFiles(
  s: RepoSource,
  parent: string,
  change: { files: { path: string; text: string | null }[]; message: string; author?: { name: string; email: string } },
): Promise<{ sha: string; nodeId: string }> {
  const parentCommit = await gh<{ tree: { sha: string } }>(s, `/git/commits/${parent}`, { method: "GET" });
  const tree = await gh<{ sha: string }>(s, "/git/trees", {
    method: "POST",
    body: {
      base_tree: parentCommit.tree.sha,
      tree: change.files.map((f) =>
        f.text === null ? { path: f.path, mode: "100644", type: "blob", sha: null } : { path: f.path, mode: "100644", type: "blob", content: f.text },
      ),
    },
  });
  const commit = await gh<{ sha: string; node_id: string }>(s, "/git/commits", {
    method: "POST",
    body: { message: change.message, tree: tree.sha, parents: [parent], ...(change.author ? { author: change.author } : {}) },
  });
  return { sha: commit.sha, nodeId: commit.node_id };
}

/** Creates one atomic Git Data API commit containing all supplied files. */
export async function createMultiFileCommit(
  s: RepoSource,
  parent: string,
  files: { path: string; text: string | null }[],
  message: string,
  author?: { name: string; email: string },
): Promise<{ sha: string; nodeId: string }> {
  if (files.length === 0) throw new GitHubWriteError(400, "No files to commit");
  return createCommitFiles(s, parent, { files, message, author });
}

/** Seeds files in a repository with no commits through the Contents API, writing directory files last. */
export async function seedEmptyRepoFiles(
  s: RepoSource,
  files: { path: string; text: string }[],
  message: string,
  author?: { name: string; email: string },
): Promise<{ sha: string }> {
  const ordered = [...files.filter((f) => !isDirectoryPath(f.path)), ...files.filter((f) => isDirectoryPath(f.path))];
  let sha = "";
  for (const file of ordered) {
    let res: Response;
    try {
      res = await fetch(`${base(s)}/contents/${file.path.split("/").map(encodeURIComponent).join("/")}`, {
        method: "PUT",
        headers: { ...headers(s.token), "Content-Type": "application/json" },
        cache: "no-store",
        body: JSON.stringify({ message, content: Buffer.from(file.text, "utf8").toString("base64"), branch: s.branch, ...(author ? { committer: author, author } : {}) }),
      });
    } catch (err) {
      throw new GitHubWriteError(0, `GitHub unreachable: ${(err as Error).message}`);
    }
    const body = (await res.json().catch(() => ({}))) as { commit?: { sha?: string }; message?: string };
    if (!res.ok || !body.commit?.sha) throw new GitHubWriteError(res.status, body.message ?? `GitHub answered ${res.status}`);
    sha = body.commit.sha;
  }
  if (!sha) throw new GitHubWriteError(400, "No files to seed");
  return { sha };
}

/**
 * Moves the branch from `before` to `after` only if it still points to `before`: a compare-and-swap,
 * like `git push --force-with-lease=main:<before>` (GraphQL updateRefs with beforeOid).
 */
export async function compareAndSwapBranch(s: RepoSource, before: string, after: string): Promise<void> {
  const repo = await gh<{ node_id: string }>(s, "", { method: "GET" });
  let res: Response;
  try {
    res = await fetch(graphqlUrl(s.apiUrl), {
      method: "POST",
      headers: { ...headers(s.token), "Content-Type": "application/json" },
      cache: "no-store",
      body: JSON.stringify({
        query: "mutation($input: UpdateRefsInput!) { updateRefs(input: $input) { clientMutationId } }",
        variables: { input: { repositoryId: repo.node_id, refUpdates: [{ name: `refs/heads/${s.branch}`, beforeOid: before, afterOid: after }] } },
      }),
    });
  } catch (err) {
    throw new GitHubWriteError(0, `GitHub unreachable: ${(err as Error).message}`);
  }
  const body = (await res.json().catch(() => ({}))) as { message?: string; errors?: { message?: string; type?: string }[] };
  if (!res.ok) throw new GitHubWriteError(res.status, body.message ?? `GitHub answered ${res.status}`);
  if (body.errors?.length) {
    const msg = body.errors.map((e) => e.message ?? e.type ?? "").join("; ");
    const status = body.errors.some((e) => e.type === "FORBIDDEN") ? 403 : body.errors.some((e) => e.type === "NOT_FOUND") ? 404 : 422;
    throw new GitHubWriteError(status, msg || "updateRefs refused");
  }
}
