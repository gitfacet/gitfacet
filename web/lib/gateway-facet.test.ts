import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, createHmac } from "node:crypto";
import { fetchFacetBlob, fetchFacetBlobs, fetchFacetBranches, fetchFacetPolicy, fetchFacetTree } from "./gateway-facet.ts";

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

test("a concurrent facet update fails once without rereading or retrying", async () => {
  let calls = 0;
  await assert.rejects(() => fetchFacetBlob({
    repoPath: "ws/gh/acme/repo",
    branch: "main",
    caller: { sub: "user_1", emails: [] },
    path: "README.md",
    expectedFacetCommit: "a".repeat(40),
  }, async () => {
    calls++;
    return new Response("changed", { status: 409 });
  }), (error: { status?: number }) => error.status === 409);
  assert.equal(calls, 1);
});

test("a concurrent facet update fails once for batch reads too", async () => {
  let calls = 0;
  await assert.rejects(() => fetchFacetBlobs({
    repoPath: "ws/gh/acme/repo",
    branch: "main",
    caller: { sub: "user_1", emails: [] },
    paths: ["README.md"],
    expectedFacetCommit: "a".repeat(40),
  }, async () => {
    calls++;
    return new Response("changed", { status: 409 });
  }), (error: { status?: number }) => error.status === 409);
  assert.equal(calls, 1);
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

test("CI policy checks bind pushers to the caller without requiring the whole directory", async () => {
  const caller = { sub: "user_bob", emails: [], iss: "https://issuer.example" };
  await fetchFacetPolicy({ repoPath: "ws/repo", branch: "main", caller, ciPushers: ["bob"] }, async (url, init) => {
    assert.equal(String(url), "https://gateway.example/internal/facet/policy");
    assert.deepEqual(JSON.parse(String(init?.body)), {
      repo_path: "ws/repo", branch: "main", caller, ci_pushers: ["bob"],
    });
    return Response.json({ status: "unlisted", upstream_head: null, entries: [], policy_files: {} });
  });
});

test("a folder admin receives a complete answer only for known runners or no sweep", async () => {
  const { fetchRunnerDeclarations } = await import("./gateway-facet.ts");
  const active = "ci-" + "a".repeat(24), old = "ci-" + "b".repeat(24);
  const caller = { iss: "https://issuer", sub: "user_1", emails: ["me@test"] };
  const head = "c".repeat(40);
  const request = { repoPath: "ws/gh/org/repo", branch: "main", caller, names: [active, old], workspaceId: "ws", repoId: "repo" };
  const read = (reply: unknown) => fetchRunnerDeclarations(request, async (_, init) => {
    assert.deepEqual(JSON.parse(String(init?.body)), { repo_path: request.repoPath, branch: "main", caller,
      runner_query: { workspace_id: "ws", repo_id: "repo", names: [active, old] } });
    return Response.json(reply);
  });
  const declarations = { [active]: ["TOKEN"], [old]: null };
  assert.deepEqual(await read({ upstream_head: head, declarations }), declarations);
  for (const invalid of [{ [old]: null }, { ...declarations, other: [] }, { ...declarations, [active]: false }, { ...declarations, [active]: [1] }]) {
    await assert.rejects(() => read({ upstream_head: head, declarations: invalid }));
  }
  await assert.rejects(() => read({ upstream_head: null, declarations }));
  await assert.rejects(() => read({ status: "unlisted" }));
  await assert.rejects(() => fetchRunnerDeclarations(request, async () => new Response(null, { status: 503 })));
});
