import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { relative, resolve, sep } from "node:path";
import { test } from "node:test";
import { parse } from "@babel/parser";
import { traverseFast, type Node } from "@babel/types";
import manifest from "../security/route-manifest.json" with { type: "json" };

const root = resolve(import.meta.dirname, "..");
const read = (file: string) => readFileSync(resolve(root, file), "utf8");
const sources = new Map<string, string>();
for (const item of readdirSync(resolve(root, "app"), { recursive: true, withFileTypes: true })) {
  if (!item.isFile()) continue;
  const file = relative(root, resolve(item.parentPath, item.name)).split(sep).join("/");
  sources.set(file, read(file));
}

function parseModule(file: string, source = read(file)) {
  return parse(source, {
    sourceType: "module",
    sourceFilename: file,
    plugins: file.endsWith(".ts") ? ["typescript"] : ["typescript", "jsx"],
  }).program;
}

const modules = new Map([...sources].filter(([file]) => /\.[cm]?[jt]sx?$/.test(file))
  .map(([file, source]) => [file, parseModule(file, source)] as const));

function nodes<T extends Node["type"]>(root: Node, type: T) {
  const found: Extract<Node, { type: T }>[] = [];
  traverseFast(root, (node) => {
    if (node.type === type) found.push(node as Extract<Node, { type: T }>);
  });
  return found;
}

function hasServerAction(file: string, source: string) {
  const program = modules.get(file);
  return program ? nodes(program, "Directive").some((d) => d.value.value === "use server")
    : /["']use server["']/.test(source);
}

const surfaces = [
  "public", "auth", "workspace-member", "workspace-admin", "repo-acl",
  "mcp", "internal-hmac", "webhook", "platform-admin", "redirect",
];

test("every app route, page and server action has exactly one current security declaration", () => {
  const discovered = new Map<string, string>();
  for (const [file, source] of sources) {
    // A page can also have inline actions. Keep a single file entry and check its origin policy below.
    if (file.endsWith("/route.ts")) discovered.set(file, "api-route");
    else if (file.endsWith("/page.tsx")) discovered.set(file, "page");
    else if (hasServerAction(file, source)) discovered.set(file, "server-action");
  }
  assert.deepEqual(manifest.map((row) => row.file).sort(), [...discovered.keys()].sort(),
    "Missing, duplicate or stale security/route-manifest.json entries");
  for (const row of manifest) {
    const { file, kind, surface, auth, tenantGuard, aclGuard, contentExposure, originGuard } = row;
    assert.equal(kind, discovered.get(file), file);
    assert.ok(surfaces.includes(surface), file);
    for (const value of [auth, tenantGuard, aclGuard]) {
      assert.ok(typeof value === "string" && value.trim(), file);
    }
    assert.ok(["none", "metadata-only", "filtered-facet-only"].includes(contentExposure), file);
    if (contentExposure === "filtered-facet-only") assert.notEqual(aclGuard, "n/a", file);
    if (kind !== "api-route") {
      assert.equal(originGuard, hasServerAction(file, sources.get(file)!) ? "exempt-server-action" : "exempt-read-only", file);
    }
    if (row.originGuardFile || row.originGuardSymbol) {
      assert.equal(originGuard, "checkOrigin", file);
      assert.ok(row.originGuardFile && row.originGuardSymbol, file);
    }
  }
});

// New write endpoints must be guarded by default. A manifest edit alone cannot exempt one.
const exemptions = new Map([
  ["app/[workspace]/mcp/route.ts", "exempt-oauth-bearer"],
  ["app/api/oauth/token/route.ts", "exempt-oauth-bearer"],
  ["app/api/auth/[...all]/route.ts", "exempt-better-auth"],
  ["app/api/forms/route.ts", "exempt-public-form"],
  ["app/api/internal/repo-access/route.ts", "exempt-hmac"],
  ["app/api/internal/repo-token/route.ts", "exempt-hmac"],
  ["app/api/internal/pulls/route.ts", "exempt-hmac"],
  ["app/api/internal/check-runs/[repoId]/route.ts", "exempt-hmac"],
  ["app/api/github/webhook/route.ts", "exempt-webhook-hmac"],
]);

function imports(program: Node, name: string, from: string) {
  return nodes(program, "ImportDeclaration").some((decl) => decl.source.value === from &&
    decl.specifiers.some((s) => s.type === "ImportSpecifier" && s.imported.type === "Identifier" &&
      s.imported.name === name && s.local.name === name));
}

function calls(body: Node, name: string) {
  return nodes(body, "CallExpression").filter((call) => call.callee.type === "Identifier" && call.callee.name === name);
}

function lookup(program: Node, name: string) {
  return nodes(program, "FunctionDeclaration").find((fn) => fn.id?.name === name) ??
    nodes(program, "VariableDeclarator").find((v) => v.id.type === "Identifier" && v.id.name === name)?.init;
}

function exportedHandlers(program: Node) {
  const handlers = new Map<string, Node>();
  assert.equal(nodes(program, "ExportAllDeclaration").length, 0, "Declare route handlers explicitly");
  for (const { declaration, specifiers } of nodes(program, "ExportNamedDeclaration")) {
    if (declaration?.type === "FunctionDeclaration" && declaration.id) handlers.set(declaration.id.name, declaration);
    if (declaration?.type === "VariableDeclaration") {
      for (const variable of declaration.declarations) {
        for (const id of nodes(variable.id, "Identifier")) handlers.set(id.name, variable.init ?? variable);
      }
    }
    for (const spec of specifiers) {
      const name = spec.exported.type === "Identifier" ? spec.exported.name : spec.exported.value;
      handlers.set(name, spec.type === "ExportSpecifier" ? lookup(program, spec.local.name) ?? spec : spec);
    }
  }
  return handlers;
}

function readsOrigin(value: Node) {
  return value.type === "CallExpression" && value.callee.type === "MemberExpression" &&
    value.callee.property.type === "Identifier" && value.callee.property.name === "get" &&
    value.callee.object.type === "MemberExpression" && value.callee.object.property.type === "Identifier" &&
    value.callee.object.property.name === "headers" && value.arguments[0]?.type === "StringLiteral" &&
    value.arguments[0].value.toLowerCase() === "origin";
}

function checksOrigin(program: Node, handler: Node) {
  // The org/team libraries share guard(ctx). The secrets route shares context with GET,
  // but must explicitly opt in to origin enforcement on each write.
  let checked = handler;
  if (calls(handler, "guard").length) checked = lookup(program, "guard") ?? handler;
  if (calls(handler, "context").some(({ arguments: args }) => args[2]?.type === "BooleanLiteral" && args[2].value)) {
    checked = lookup(program, "context") ?? handler;
  }
  return nodes(checked, "IfStatement").some(({ test, consequent }) => {
    const condition = test.type === "LogicalExpression" && test.operator === "&&" ? test.right : test;
    if (condition.type !== "UnaryExpression" || condition.operator !== "!") return false;
    const call = condition.argument;
    if (call.type !== "CallExpression" || call.callee.type !== "Identifier" || call.callee.name !== "checkOrigin") return false;
    const origin = call.arguments[0];
    return (readsOrigin(origin) || (origin.type === "MemberExpression" &&
      origin.property.type === "Identifier" && origin.property.name === "origin")) &&
      nodes(consequent, "ReturnStatement").some((ret) => nodes(ret, "NumericLiteral").some((n) => n.value === 403));
  });
}

test("every mutating handler enforces the declared origin check or a reviewed exemption", () => {
  for (const row of manifest.filter((r) => r.kind === "api-route")) {
    const { file, originGuard, originGuardFile, originGuardSymbol } = row;
    const program = modules.get(file)!;
    const methods = ["POST", "PUT", "PATCH", "DELETE"];
    const gitRedirect = file.endsWith("/info/refs/route.ts");
    if (gitRedirect) methods.push("HEAD", "OPTIONS");
    const writes = [...exportedHandlers(program)].filter(([method]) => methods.includes(method));
    if (!writes.length) {
      assert.equal(originGuard, "exempt-read-only", file);
      continue;
    }
    const exemption = exemptions.get(file);
    if (exemption) {
      assert.equal(originGuard, exemption, file);
      continue;
    }
    for (const [method, handler] of writes) {
      const label = method + " " + file;
      if (gitRedirect && originGuard === "exempt-read-only") {
        assert.ok(imports(program, "methodNotAllowed", "@/lib/git-info-refs-redirect"), label);
        assert.ok(handler.type === "FunctionDeclaration" && handler.body.body.length === 1, label);
        const only = handler.body.body[0];
        assert.ok(only.type === "ReturnStatement" && only.argument?.type === "CallExpression" &&
          only.argument.callee.type === "Identifier" && only.argument.callee.name === "methodNotAllowed" &&
          only.argument.arguments.length === 0, label);
        continue;
      }
      assert.equal(originGuard, "checkOrigin", label);
      if (originGuardFile && originGuardSymbol) {
        assert.match(originGuardFile, /^lib\/[\w-]+\.ts$/, label);
        assert.ok(imports(program, originGuardSymbol, "@/" + originGuardFile.slice(0, -3)), label);
        const delegated = calls(handler, originGuardSymbol);
        assert.ok(delegated.length, label + " must call " + originGuardSymbol);
        for (const call of delegated) {
          const first = call.arguments[0];
          assert.ok((first.type === "Identifier" && first.name === "req") ||
            (first.type === "ObjectExpression" && first.properties.some((p) =>
              p.type === "ObjectProperty" && p.key.type === "Identifier" && p.key.name === "origin" &&
              readsOrigin(p.value))), label + " must forward the request origin");
        }
        const helper = parseModule(originGuardFile);
        assert.ok(originGuardFile === "lib/org.ts" || imports(helper, "checkOrigin", "./org.ts"), label);
        const target = lookup(helper, originGuardSymbol);
        assert.ok(target && checksOrigin(helper, target), label + " must enforce checkOrigin in " + originGuardFile);
      } else {
        assert.ok(imports(program, "checkOrigin", "@/lib/org") && checksOrigin(program, handler),
          label + " must enforce checkOrigin");
      }
    }
  }
});

test("SEC-29: app code cannot read raw repository content or bypass the server facet reader", () => {
  for (const [file, source] of sources) {
    const program = modules.get(file);
    // Inspect names before aliasing, including property access and dynamic imports.
    if (program) {
      const literals = nodes(program, "StringLiteral").map((n) => n.value)
        .concat(nodes(program, "TemplateElement").map((n) => n.value.cooked ?? n.value.raw));
      const names = new Set([...nodes(program, "Identifier").map((n) => n.name), ...literals]);
      for (const name of ["rawText", "rawBlobText", "fetchFacetBlob", "tryRawText"]) {
        assert.ok(!names.has(name), file + " must not use " + name);
      }
      const github = names.has("githubApiUrl") || literals.some((s) => /api\.github\.com|\/repos\//.test(s));
      for (const literal of literals) {
        assert.doesNotMatch(literal, /\/git\/blobs\b/, file);
        if (github) assert.doesNotMatch(literal, /\/contents\b/, file);
      }
    } else {
      assert.doesNotMatch(source, /\b(?:rawText|rawBlobText|tryRawText|fetchFacetBlob)\b/, file);
    }
    assert.doesNotMatch(source, /\/repos\/[^\s"'`]*?\/contents\b|\/git\/blobs\b/, file);
  }
});

test("SEC-29: web routes and repository writer contain no direct GitHub content or ACL calls", () => {
  const forbidden = /(?:@\/lib\/github(?:["']|$)|loadRepo|rawText|headSha|createMultiFileCommit|seedEmptyRepoFiles|compareAndSwapBranch|readTokenForRepo|writeTokenForRepo)/;
  for (const [file, source] of sources) assert.doesNotMatch(source, forbidden, file);
  assert.doesNotMatch(read("lib/server/repo-write.ts"), forbidden, "lib/server/repo-write.ts");
});

test("repo-access uses only signed metadata authorization and has no GitHub client", () => {
  const file = "app/api/internal/repo-access/route.ts";
  const program = modules.get(file)!;
  const handler = exportedHandlers(program).get("POST")!;
  assert.ok(imports(program, "handleRepoAccessRequest", "@/lib/internal-api"));
  assert.equal(calls(handler, "handleRepoAccessRequest").length, 1);
  assert.equal(calls(handler, "repoAccessDeps").length, 1);
  const forbidden = /api\.github\.com|\bfetch\b|githubClient|[Rr]epoToken|github_token|expires_at|privateKey/;
  assert.doesNotMatch(read(file), forbidden);
  for (const [source, name] of [
    ["lib/internal-api.ts", "handleRepoAccessRequest"],
    ["lib/server/wiring.ts", "repoAccessDeps"],
    ["lib/repo-token.ts", "authorizeRepo"],
    ["lib/repo-token.ts", "resolveRepoAccess"],
  ]) {
    const fn = lookup(parseModule(source), name)!;
    assert.doesNotMatch(read(source).slice(fn.start!, fn.end!), forbidden, name);
  }
});
