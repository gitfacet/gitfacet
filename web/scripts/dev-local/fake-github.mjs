// A fake GitHub API for local development: serves the read endpoints the web app uses
// (installation tokens, branch head, tree, file contents) from fixtures.mjs. Writes are refused.
//
//   node scripts/dev-local/fake-github.mjs            # listens on 127.0.0.1:18090 (FAKE_GITHUB_PORT)
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { INSTALLATION, REPOS } from "./fixtures.mjs";

const PORT = Number(process.env.FAKE_GITHUB_PORT || 18090);
const sha1 = (s) => createHash("sha1").update(s).digest("hex");

/** Commit sha, tree and blobs of each repository, derived from its files. */
const repos = new Map(
  Object.entries(REPOS).map(([full, r]) => {
    const files = Object.entries(r.files);
    const dirs = new Set();
    for (const [p] of files) {
      const parts = p.split("/");
      for (let i = 1; i < parts.length; i++) dirs.add(parts.slice(0, i).join("/"));
    }
    const tree = [
      ...[...dirs].map((path) => ({ path, type: "tree", sha: sha1(`tree:${full}:${path}`) })),
      ...files.map(([path, text]) => ({ path, type: "blob", size: Buffer.byteLength(text), sha: sha1(text) })),
    ].sort((a, b) => a.path.localeCompare(b.path));
    return [full, { ...r, full, sha: files.length ? sha1(JSON.stringify(r.files)) : null, tree }];
  }),
);

const ghRepo = (r) => ({
  id: r.id,
  name: r.full.split("/")[1],
  full_name: r.full,
  private: true,
  default_branch: "main",
  owner: { login: INSTALLATION.login, id: INSTALLATION.accountId, type: "Organization" },
  html_url: `http://127.0.0.1:${PORT}/web/${r.full}`,
});

function send(res, status, body, type = "application/json") {
  res.writeHead(status, { "Content-Type": type });
  res.end(typeof body === "string" ? body : JSON.stringify(body));
}

const server = createServer((req, res) => {
  const url = new URL(req.url, `http://127.0.0.1:${PORT}`);
  const path = decodeURIComponent(url.pathname);
  const log = (status) => console.log(`fake-github ${req.method} ${url.pathname}${url.search} -> ${status}`);
  const reply = (status, body, type) => {
    log(status);
    send(res, status, body, type);
  };

  let m;
  if (req.method === "POST" && (m = path.match(/^\/app\/installations\/(\d+)\/access_tokens$/))) {
    return reply(201, { token: `ghs_local_${m[1]}`, expires_at: new Date(Date.now() + 3600_000).toISOString() });
  }
  if (req.method === "GET" && (m = path.match(/^\/app\/installations\/(\d+)$/))) {
    return reply(200, {
      id: Number(m[1]),
      account: { login: INSTALLATION.login, id: INSTALLATION.accountId, type: "Organization" },
      repository_selection: "selected",
      html_url: `http://127.0.0.1:${PORT}/web/settings/installations/${m[1]}`,
      suspended_at: null,
    });
  }
  if (req.method === "GET" && path === "/installation/repositories") {
    const list = [...repos.values()].map(ghRepo);
    return reply(200, { total_count: list.length, repositories: list });
  }

  m = path.match(/^\/repos\/([^/]+)\/([^/]+)(\/.*)?$/);
  const repo = m && repos.get(`${m[1]}/${m[2]}`.toLowerCase());
  if (!repo) return reply(404, { message: "Not Found" });
  if (req.method !== "GET") return reply(403, { message: "The local fake GitHub is read-only" });
  const rest = m[3] ?? "";

  if (rest === "") return reply(200, ghRepo(repo));
  if (/^\/commits\/[^/]+$/.test(rest)) {
    if (!repo.sha) return reply(409, { message: "Git Repository is empty." });
    return reply(200, repo.sha, "text/plain");
  }
  if ((m = rest.match(/^\/git\/trees\/([0-9a-f]{40})$/))) {
    if (m[1] !== repo.sha) return reply(404, { message: "Not Found" });
    return reply(200, { sha: repo.sha, truncated: false, tree: repo.tree });
  }
  if ((m = rest.match(/^\/git\/blobs\/([0-9a-f]{40})$/))) {
    const text = Object.values(repo.files).find((t) => sha1(t) === m[1]);
    if (text === undefined) return reply(404, { message: "Not Found" });
    return reply(200, { sha: m[1], encoding: "base64", content: Buffer.from(text).toString("base64") });
  }
  if ((m = rest.match(/^\/contents\/(.+)$/))) {
    const text = repo.files[m[1]];
    if (text === undefined) return reply(404, { message: "Not Found" });
    return reply(200, text, "text/plain; charset=utf-8");
  }
  return reply(404, { message: "Not Found" });
});

server.listen(PORT, "127.0.0.1", () => console.log(`fake-github listening on http://127.0.0.1:${PORT}`));
