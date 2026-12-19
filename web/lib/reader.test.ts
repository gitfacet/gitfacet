import { test } from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import { canReadFile, findNode, isSafePath, pageNode, pageTitle, parseInline, parseMarkdown, readmeOf, resolveReaderCore, resolveRelative, visibleTree } from "./reader.ts";

const FILES: Record<string, string> = {
  ".org/users.yaml": "version: 2\nusers:\n  root:\n    sub: user_r\n",
  ".org/groups/eng.yaml": "members:\n  - alice\n",
  ".permissions": "version: 2\ngrants:\n  \"@eng\": read\n  root: admin\n", // root is the repository admin
  "README.md": "# Acme\n",
  "hr/.permissions": "version: 2\ninherit: false\ngrants:\n  bob: read\nfiles:\n  shared.md:\n    grants:\n      alice: read\n",
  "hr/salaries.md": "secret",
  "hr/salaries.csv": "name,amount",
  "hr/payroll.js": "secret()",
  "hr/badge.png": "png",
  "hr/shared.md": "# Shared",
  "dev/README.md": "# Dev",
  "dev/stack.md": "stack",
};
const dirs = new Set(Object.keys(FILES).flatMap((p) => p.split("/").slice(0, -1).map((_, i, a) => a.slice(0, i + 1).join("/"))));
const model = await buildModel(
  [...[...dirs].map((path) => ({ path, type: "dir" as const })), ...Object.keys(FILES).map((path) => ({ path, type: "file" as const }))],
  async (p) => FILES[p],
);

test("visible tree hides what the user can't read and keeps the way to shared files", () => {
  const tree = visibleTree(model, "alice");
  const paths: string[] = [];
  const walk = (n: typeof tree) => n.children?.forEach((c) => (paths.push(c.path), walk(c)));
  walk(tree);
  assert.ok(paths.includes("dev/stack.md"));
  assert.ok(paths.includes("hr"), "hr is traversable");
  assert.ok(paths.includes("hr/shared.md"));
  assert.ok(!paths.includes("hr/salaries.md"));
  assert.equal(findNode(tree, "hr/salaries.md"), null);
  assert.equal(findNode(tree, "dev")?.children?.[0].path, "dev/README.md");
  assert.equal(readmeOf(findNode(tree, "dev")!)?.path, "dev/README.md");
});

test("file rights come from the resolver", () => {
  assert.equal(canReadFile(model, "alice", "hr/salaries.md"), false);
  assert.equal(canReadFile(model, "alice", "hr/shared.md"), true);
  assert.equal(canReadFile(model, "bob", "hr/salaries.md"), true);
  assert.equal(canReadFile(model, "nobody", "README.md"), false);
  // A repository admin reads everything except `inherit: false` folders that don't grant them.
  assert.deepEqual(model.org.admins, ["root"]);
  assert.equal(canReadFile(model, "root", "README.md"), true);
  assert.equal(canReadFile(model, "root", "hr/salaries.md"), false);
});

test("reader core rejects the same subject from another issuer", async () => {
  const issuerModel = await buildModel(
    [
      { path: ".org/users.yaml", type: "file" },
      { path: ".permissions", type: "file" },
      { path: "README.md", type: "file" },
    ],
    async (p) =>
      p === ".org/users.yaml"
        ? "version: 2\nusers:\n  root:\n    iss: https://issuer-a.example/\n    sub: user_r\n"
        : p === ".permissions"
          ? 'version: 2\ngrants:\n  root: admin\n'
          : "# Acme\n",
  );
  const result = await resolveReaderCore(
    { sub: "user_r", emails: [], iss: "https://issuer-b.example" },
    "acme",
    "owner/repo",
    {
      workspace: { slug: "acme", name: "Acme" },
      record: { id: "repo", workspaceId: "ws", installationId: 1, githubRepo: "owner/repo", githubRepoId: 1, defaultBranch: "main", private: true, enabled: true },
    },
    {
      buildSource: async () => ({}),
      loadRepo: async () => ({ sha: "a".repeat(40), model: issuerModel }),
    },
  );
  assert.equal(result.kind, "ok");
  assert.equal(result.kind === "ok" ? result.me : null, null);
});

test("reader core maps an empty facet repository to an empty state", async () => {
  const result = await resolveReaderCore(
    { sub: "user_r", emails: [] },
    "acme",
    "owner/repo",
    {
      workspace: { slug: "acme", name: "Acme" },
      record: { id: "repo", workspaceId: "ws", installationId: 1, githubRepo: "owner/repo", githubRepoId: 1, defaultBranch: "main", private: true, enabled: true },
    },
    {
      buildSource: async () => ({}),
      loadRepo: async () => ({ emptyRepo: true, sha: "", model: { entries: [], perms: {}, org: { admins: [], groups: {} } } }),
    },
  );
  assert.equal(result.kind, "empty");
});

test("reader page: a hidden path and a missing one get the same answer, whatever the extension", () => {
  const tree = visibleTree(model, "alice");
  for (const ext of ["md", "csv", "js", "png"]) {
    // hr/salaries.md, hr/salaries.csv, hr/payroll.js, hr/badge.png are hidden from alice.
    const hidden = { md: "hr/salaries.md", csv: "hr/salaries.csv", js: "hr/payroll.js", png: "hr/badge.png" }[ext]!;
    assert.equal(pageNode(tree, model, "alice", hidden), null, hidden);
    assert.equal(pageNode(tree, model, "alice", `hr/missing.${ext}`), null);
    assert.equal(pageNode(tree, model, "alice", `nowhere/missing.${ext}`), null);
    // Positive control: someone with rights gets the file.
    assert.equal(pageNode(visibleTree(model, "bob"), model, "bob", hidden)?.path, hidden);
  }
  // Not in the directory (no rights at all): nothing, not even the root's files.
  assert.equal(pageNode(visibleTree(model, ""), model, "", "README.md"), null);
  assert.equal(pageNode(tree, model, "alice", "hr/shared.md")?.path, "hr/shared.md");
});

test("paths and relative links", () => {
  assert.equal(isSafePath("a/../b"), false);
  assert.equal(isSafePath("a//b"), false);
  assert.equal(isSafePath("a/b.md"), true);
  assert.equal(resolveRelative("dev/stack.md", "../hr/shared.md#top"), "hr/shared.md");
  assert.equal(resolveRelative("README.md", "../x.md"), null);
  assert.equal(resolveRelative("dev/a.md", "/hr/my%20file.md"), "hr/my file.md");
});

test("page titles", () => {
  assert.equal(pageTitle("dev/stack.md", "---\ntitle: x\n---\n# The stack\n"), "The stack");
  assert.equal(pageTitle("dev/stack.md", "no heading"), "stack");
  assert.equal(pageTitle("src/main.rs"), "main.rs");
});

test("markdown blocks", () => {
  const md = [
    "# Title",
    "",
    "Intro **bold** and `code`.",
    "",
    "- [x] done",
    "- todo",
    "  - nested",
    "",
    "1. one",
    "2. two",
    "",
    "> quoted",
    "",
    "| a | b |",
    "|:--|--:|",
    "| 1 | 2 |",
    "",
    "```ts",
    "const x = 1;",
    "```",
    "---",
    "<script>alert(1)</script>",
  ].join("\n");
  const blocks = parseMarkdown(md);
  assert.deepEqual(blocks.map((b) => b.t), ["heading", "p", "list", "list", "quote", "table", "code", "hr", "p"]);
  const list = blocks[2] as Extract<(typeof blocks)[number], { t: "list" }>;
  assert.equal(list.items[0].task, true);
  assert.equal(list.items[1].c[1].t, "list");
  const table = blocks[5] as Extract<(typeof blocks)[number], { t: "table" }>;
  assert.deepEqual(table.align, ["left", "right"]);
  assert.deepEqual((blocks[8] as { c: unknown }).c, [{ t: "text", v: "<script>alert(1)</script>" }]);
});

test("markdown inline", () => {
  assert.deepEqual(parseInline("a [link](./b.md) snake_case_name *em*"), [
    { t: "text", v: "a " },
    { t: "link", href: "./b.md", c: [{ t: "text", v: "link" }] },
    { t: "text", v: " snake_case_name " },
    { t: "em", c: [{ t: "text", v: "em" }] },
  ]);
  assert.deepEqual(parseInline("see https://x.dev/a."), [
    { t: "text", v: "see " },
    { t: "link", href: "https://x.dev/a", c: [{ t: "text", v: "https://x.dev/a" }] },
    { t: "text", v: "." },
  ]);
});
