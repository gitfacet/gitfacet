import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, createHmac } from "node:crypto";
import { fetchFacetBlob, fetchFacetBlobs, fetchFacetBranches, fetchFacetTree } from "./gateway-facet.ts";

process.env.GITACL_GATEWAY_INTERNAL_URL = "https://gateway.example";
process.env.INTERNAL_API_SECRET = "a".repeat(32);

test("facet requests use snake_case payloads and HMAC headers", async () => {
  let captured: { url: string; init: RequestInit } | undefined;
  const response = new Response(JSON.stringify({ status: "empty_repo" }), { status: 200 });
  await fetchFacetTree({ repoPath: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] } }, async (url, init) => {
    captured = { url: String(url), init };
    return response;
  });
  assert.equal(captured?.url, "https://gateway.example/internal/facet/tree");
  const body = String(captured?.init.body);
  assert.deepEqual(JSON.parse(body), { repo_path: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] } });
  const headers = captured?.init.headers as Record<string, string>;
  const canonical = `POST\n/internal/facet/tree\n${headers["x-gitfacet-timestamp"]}\n${headers["x-gitfacet-nonce"]}\n${createHash("sha256").update(body).digest("hex")}`;
  assert.equal(headers["x-gitfacet-signature"], `sha256=${createHmac("sha256", process.env.INTERNAL_API_SECRET!).update(canonical).digest("hex")}`);
});

test("batch facet requests map repoPath to repo_path", async () => {
  let body = "";
  await fetchFacetBlobs({ repoPath: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] }, paths: ["README.md"] }, async (_url, init) => {
    body = String(init.body);
    return new Response(JSON.stringify({ facet_commit: "abc", blobs: { "README.md": null } }), { status: 200 });
  });
  assert.deepEqual(JSON.parse(body), { repo_path: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] }, paths: ["README.md"] });
});

test("blob requests transmit the expected facet commit pin", async () => {
  let single = "";
  await fetchFacetBlob({ repoPath: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] }, path: "README.md", expectedFacetCommit: "a".repeat(40) }, async (_url, init) => {
    single = String(init.body);
    return new Response(JSON.stringify({ facet_commit: "a".repeat(40), blob_sha: "b".repeat(40), size: 0, content_base64: "" }), { status: 200 });
  });
  assert.equal(JSON.parse(single).expected_facet_commit, "a".repeat(40));
  let batch = "";
  await fetchFacetBlobs({ repoPath: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] }, paths: ["README.md"], expectedFacetCommit: "c".repeat(40) }, async (_url, init) => {
    batch = String(init.body);
    return new Response(JSON.stringify({ facet_commit: "c".repeat(40), blobs: { "README.md": null } }), { status: 200 });
  });
  assert.equal(JSON.parse(batch).expected_facet_commit, "c".repeat(40));
});

test("a concurrent facet update is reread once before retrying the blob", async () => {
  const commits = ["a".repeat(40), "b".repeat(40)];
  const pins: string[] = [];
  let calls = 0;
  const out = await fetchFacetBlob({
    repoPath: "ws/gh/acme/repo",
    branch: "main",
    caller: { sub: "user_1", emails: [] },
    path: "README.md",
    expectedFacetCommit: commits[0],
  }, async (url, init) => {
    calls++;
    const body = JSON.parse(String(init.body));
    if (String(url).endsWith("/blob") && calls === 1) {
      pins.push(body.expected_facet_commit);
      return new Response("changed", { status: 409 });
    }
    if (String(url).endsWith("/tree")) {
      return new Response(JSON.stringify({ status: "ok", facet_commit: commits[1] }), { status: 200 });
    }
    pins.push(body.expected_facet_commit);
    return new Response(JSON.stringify({ facet_commit: commits[1], blob_sha: "c".repeat(40), size: 0, content_base64: "" }), { status: 200 });
  });
  assert.equal(out.facet_commit, commits[1]);
  assert.deepEqual(pins, commits);
});

test("a concurrent facet update is reread once before retrying batch blobs", async () => {
  const commits = ["a".repeat(40), "b".repeat(40)];
  const pins: string[] = [];
  let calls = 0;
  const out = await fetchFacetBlobs({
    repoPath: "ws/gh/acme/repo",
    branch: "main",
    caller: { sub: "user_1", emails: [] },
    paths: ["README.md"],
    expectedFacetCommit: commits[0],
  }, async (url, init) => {
    calls++;
    const body = JSON.parse(String(init.body));
    if (String(url).endsWith("/blobs") && calls === 1) {
      pins.push(body.expected_facet_commit);
      return new Response("changed", { status: 409 });
    }
    if (String(url).endsWith("/tree")) {
      return new Response(JSON.stringify({ status: "ok", facet_commit: commits[1] }), { status: 200 });
    }
    pins.push(body.expected_facet_commit);
    return new Response(JSON.stringify({ facet_commit: commits[1], blobs: { "README.md": null } }), { status: 200 });
  });
  assert.equal(out.facet_commit, commits[1]);
  assert.deepEqual(pins, commits);
});

test("branch facet requests use the same HMAC protocol and parse visible branches", async () => {
  let captured: { url: string; init: RequestInit } | undefined;
  await fetchFacetBranches({ repoPath: "ws/gh/acme/repo", caller: { sub: "user_1", emails: ["a@example.com"] } }, async (url, init) => {
    captured = { url: String(url), init };
    return new Response(JSON.stringify({
      status: "ok",
      default_branch: "main",
      branches: [{ name: "main", facet_commit: "a".repeat(40) }, { name: "feature/docs", facet_commit: "b".repeat(40) }],
    }), { status: 200 });
  });
  assert.equal(captured?.url, "https://gateway.example/internal/facet/branches");
  const body = String(captured?.init.body);
  assert.deepEqual(JSON.parse(body), { repo_path: "ws/gh/acme/repo", caller: { sub: "user_1", emails: ["a@example.com"] } });
  const headers = captured?.init.headers as Record<string, string>;
  const canonical = `POST\n/internal/facet/branches\n${headers["x-gitfacet-timestamp"]}\n${headers["x-gitfacet-nonce"]}\n${createHash("sha256").update(body).digest("hex")}`;
  assert.equal(headers["x-gitfacet-signature"], `sha256=${createHmac("sha256", process.env.INTERNAL_API_SECRET!).update(canonical).digest("hex")}`);
  assert.deepEqual(await fetchFacetBranches({ repoPath: "ws/gh/acme/repo", caller: { sub: "user_1", emails: [] } }, async () => new Response(JSON.stringify({ status: "empty", default_branch: "main", branches: [] }))), {
    status: "empty", default_branch: "main", branches: [],
  });
});

test("facet gateway failures fail closed", async () => {
  await assert.rejects(() => fetchFacetTree({ repoPath: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] } }, async () => new Response("error", { status: 503 })));
});

test("facet gateway configuration fails closed when environment is missing or invalid", async () => {
  const previous = { url: process.env.GITACL_GATEWAY_INTERNAL_URL, secret: process.env.INTERNAL_API_SECRET };
  try {
    delete process.env.GITACL_GATEWAY_INTERNAL_URL;
    delete process.env.INTERNAL_API_SECRET;
    await assert.rejects(() => fetchFacetTree({ repoPath: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] } }));
    process.env.GITACL_GATEWAY_INTERNAL_URL = "file:///tmp/gateway";
    process.env.INTERNAL_API_SECRET = "a".repeat(32);
    await assert.rejects(() => fetchFacetTree({ repoPath: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] } }));
    process.env.GITACL_GATEWAY_INTERNAL_URL = "https://gateway.example";
    process.env.INTERNAL_API_SECRET = "short";
    await assert.rejects(() => fetchFacetTree({ repoPath: "ws/gh/acme/repo", branch: "main", caller: { sub: "user_1", emails: [] } }));
  } finally {
    if (previous.url === undefined) delete process.env.GITACL_GATEWAY_INTERNAL_URL; else process.env.GITACL_GATEWAY_INTERNAL_URL = previous.url;
    if (previous.secret === undefined) delete process.env.INTERNAL_API_SECRET; else process.env.INTERNAL_API_SECRET = previous.secret;
  }
});
