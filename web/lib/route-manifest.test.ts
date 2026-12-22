import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { relative, resolve, sep } from "node:path";
import { test } from "node:test";
import { parse, parseExpression } from "@babel/parser";
import { isNodesEquivalent, traverseFast, type Node } from "@babel/types";
import manifest from "../security/route-manifest.json" with { type: "json" };

const root = resolve(import.meta.dirname, "..");
const read = (file: string) => readFileSync(resolve(root, file), "utf8");
const sources = new Map<string, string>();
const modules = new Map<string, ReturnType<typeof parseModule>>();
for (const item of readdirSync(resolve(root, "app"), { recursive: true, withFileTypes: true })) {
  if (!item.isFile()) continue;
  const file = relative(root, resolve(item.parentPath, item.name)).split(sep).join("/");
  sources.set(file, read(file));
  if (/\.[cm]?[jt]sx?$/.test(file)) modules.set(file, parseModule(file, sources.get(file)));
}

function parseModule(file: string, source = read(file)) {
  return parse(source, {
    sourceType: "module",
    sourceFilename: file,
    plugins: file.endsWith(".ts") ? ["typescript"] : ["typescript", "jsx"],
  }).program;
}

function nodes<T extends Node["type"]>(root: Node, type: T) {
  const found: Extract<Node, { type: T }>[] = [];
  traverseFast(root, (node) => {
    if (node.type === type) found.push(node as Extract<Node, { type: T }>);
  });
  return found;
}

function hasServerAction(program: Node) {
  return nodes(program, "Directive").some((d) => d.value.value === "use server");
}

const surfaces = [
  "public", "auth", "workspace-member", "workspace-admin", "repo-acl",
  "mcp", "internal-hmac", "internal-ci", "webhook", "platform-admin", "redirect",
];

test("every app route, page and server action has exactly one current security declaration", () => {
  const discovered = new Map<string, string>();
  for (const [file, program] of modules) {
    // A page can also have inline actions. Keep a single file entry and check its origin policy below.
    if (/\/route\.[jt]sx?$/.test(file)) discovered.set(file, "api-route");
    else if (/\/page\.[jt]sx?$/.test(file)) discovered.set(file, "page");
    else if (hasServerAction(program)) discovered.set(file, "server-action");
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
    assert.ok(["none", "metadata-only", "filtered-facet-only", "authorized-ci-logs", "ci-job-credentials"].includes(contentExposure), file);
    if (["filtered-facet-only", "authorized-ci-logs", "ci-job-credentials"].includes(contentExposure)) {
      assert.notEqual(aclGuard, "n/a", file);
    }
    if (kind !== "api-route") {
      assert.equal(originGuard, hasServerAction(modules.get(file)!) ? "exempt-server-action" : "exempt-read-only", file);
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
  ["app/api/internal/repo-token/route.ts", "exempt-hmac"],
  ["app/api/internal/ci/dispatch/route.ts", "exempt-hmac"],
  ["app/api/internal/ci/branch-pushers/route.ts", "exempt-hmac"],
  ["app/api/internal/ci/reconcile/route.ts", "exempt-hmac"],
  ["app/api/internal/ci/claim/route.ts", "exempt-runner-oidc"],
  ["app/api/internal/ci/callback/route.ts", "exempt-callback-token"],
  ["app/api/internal/secrets/route.ts", "exempt-hmac"],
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
  // Next.js permits aliases such as an exported POST bound to the GET handler.
  for (const [name, handler] of handlers) {
    if (handler.type === "Identifier") handlers.set(name, lookup(program, handler.name) ?? handler);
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
      rejectsForbidden(consequent);
  });
}

function rejectsForbidden(body: Node) {
  return [...nodes(body, "ReturnStatement"), ...nodes(body, "ThrowStatement")]
    .some((exit) => nodes(exit, "NumericLiteral").some((n) => n.value === 403));
}

// The secrets API also serves non-browser clients. An absent header is allowed.
// Assert both the actual callback wired by this route and its use by each service.
function checkSecretsOrigin(program: Node, handler: Node, method: string) {
  assert.ok(method === "PUT" || method === "DELETE");
  const symbol = method === "PUT" ? "handleSecretsPut" : "handleSecretsDelete";
  assert.ok(imports(program, symbol, "@/lib/ci-secrets-service"));
  assert.ok(imports(program, "secretHandlers", "@/lib/server/ci-secret-handlers"));
  const delegated = calls(handler, symbol);
  assert.equal(delegated.length, 1);
  assert.ok(isNodesEquivalent(delegated[0], parseExpression(
    `${symbol}(req, secretHandlers(req, workspace, repoId))`,
  )));

  const helper = parseModule("lib/server/ci-secret-handlers.ts");
  assert.ok(imports(helper, "checkOrigin", "../org") || imports(helper, "checkOrigin", "@/lib/org"));
  const fn = lookup(helper, "secretHandlers");
  assert.ok(fn?.type === "FunctionDeclaration");
  const returned = fn.body.body.find((stmt) => stmt.type === "ReturnStatement");
  assert.ok(returned?.argument?.type === "ObjectExpression");
  const guard = returned.argument.properties.find((p) =>
    p.type === "ObjectProperty" && p.key.type === "Identifier" && p.key.name === "checkOrigin");
  assert.ok(guard?.type === "ObjectProperty" && isNodesEquivalent(guard.value, parseExpression(
    'request => !request.headers.has("origin") || checkOrigin(request.headers.get("origin"), process.env.APP_URL)',
  )));
  const service = lookup(parseModule("lib/ci-secrets-service.ts"), symbol)!;
  const first = service.type === "FunctionDeclaration" && service.body.body[0];
  assert.ok(first && first.type === "IfStatement" && isNodesEquivalent(
    first.test, parseExpression("deps.checkOrigin && !deps.checkOrigin(request)"),
  ));
  const rejection = first.consequent;
  assert.ok(rejection.type === "ReturnStatement" && rejection.argument?.type === "CallExpression" &&
    rejection.argument.callee.type === "Identifier" && rejection.argument.callee.name === "noStore" &&
    isNodesEquivalent(rejection.argument.arguments[1], parseExpression("({ status: 403 })")));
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
      if (file === "app/api/v1/workspaces/[workspace]/repos/[repoId]/secrets/route.ts") {
        assert.equal(originGuard, "checkOrigin-if-present", label);
        checkSecretsOrigin(program, handler, method);
        continue;
      }
      assert.equal(originGuard, "checkOrigin", label);
      if (originGuardFile && originGuardSymbol) {
        assert.match(originGuardFile, /^lib\/(?:server\/)?[\w-]+\.ts$/, label);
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
        assert.ok(originGuardFile === "lib/org.ts" || imports(helper, "checkOrigin", "./org.ts") || imports(helper, "checkOrigin", "@/lib/org"), label);
        const target = lookup(helper, originGuardSymbol);
        assert.ok(target && checksOrigin(helper, target), label + " must enforce checkOrigin in " + originGuardFile);
      } else {
        assert.ok(imports(program, "checkOrigin", "@/lib/org") && checksOrigin(program, handler),
          label + " must enforce checkOrigin");
      }
    }
  }
});

// Fold literal fragments before inspecting endpoint paths or computed property names.
function stringShape(node: Node, constants: ReadonlyMap<string, string>): string {
  if (node.type === "Identifier") return constants.get(node.name) ?? "{dynamic}";
  if (node.type === "TSAsExpression" || node.type === "TSSatisfiesExpression") {
    return stringShape(node.expression, constants);
  }
  if (node.type === "StringLiteral") return node.value;
  if (node.type === "BinaryExpression" && node.operator === "+") {
    return stringShape(node.left, constants) + stringShape(node.right, constants);
  }
  if (node.type === "TemplateLiteral") {
    return node.quasis.map((q, i) => (q.value.cooked ?? q.value.raw) +
      (i < node.expressions.length ? stringShape(node.expressions[i], constants) : "")).join("");
  }
  return "{dynamic}";
}

function checkReaderBoundary(file: string, program: Node) {
  const forbidden = new Set([
    "rawText", "rawBlobText", "fetchFacetBlob", "tryRawText", "headSha", "tryHeadSha",
    "loadAclFilesAt", "loadRepo", "createMultiFileCommit", "seedEmptyRepoFiles",
    "compareAndSwapBranch", "readTokenForRepo", "writeTokenForRepo", "@/lib/github",
  ]);
  const constants = new Map<string, string>();
  for (const declaration of nodes(program, "VariableDeclaration")) {
    if (declaration.kind !== "const") continue;
    for (const { id, init } of declaration.declarations) {
      if (id.type === "Identifier" && init) constants.set(id.name, stringShape(init, constants));
    }
  }
  const ids = nodes(program, "Identifier");
  for (const id of ids) {
    assert.ok(!forbidden.has(id.name), file + " must not use " + id.name);
  }
  const strings = [...nodes(program, "StringLiteral"), ...nodes(program, "TemplateLiteral"),
    ...nodes(program, "BinaryExpression")].map((node) => stringShape(node, constants));
  // A property key may be an identifier bound to a constant expression.
  traverseFast(program, (node) => {
    if ((node.type === "ObjectProperty" || node.type === "ObjectMethod") && node.computed) {
      strings.push(stringShape(node.key, constants));
    }
    if ((node.type === "MemberExpression" || node.type === "OptionalMemberExpression") && node.computed) {
      strings.push(stringShape(node.property, constants));
    }
    if (node.type === "CallExpression" && node.callee.type === "MemberExpression" &&
        node.callee.object.type === "Identifier" && node.callee.object.name === "Object" &&
        node.callee.property.type === "Identifier" && node.callee.property.name === "defineProperty" &&
        node.arguments[1]) strings.push(stringShape(node.arguments[1], constants));
  });
  const github = ids.some((id) => id.name === "githubApiUrl") ||
    strings.some((s) => s.includes("api.github.com") || s.includes("/repos/"));
  for (const value of strings) {
    assert.ok(!forbidden.has(value), file + " must not use " + value);
    const parts = value.split(/[/?#]/);
    assert.ok(!parts.some((part, i) => part === "git" && parts[i + 1] === "blobs"), file);
    if (github) assert.ok(!parts.includes("contents"), file);
  }
}

test("SEC-29: app code cannot bypass the server facet reader", () => {
  for (const [file, program] of modules) checkReaderBoundary(file, program);
});

test("reader boundary detects aliases and computed names without scanning comments", () => {
  const check = (source: string) => checkReaderBoundary("sample.ts", parseModule("sample.ts", source));
  check("// fetchFacetBlob");
  assert.throws(() => check('import { fetchFacetBlob as read } from "@/lib/gateway-facet"'));
  assert.throws(() => check('const prefix = "head"; const key = prefix + "Sha"; Object.defineProperty(deps, key, {})'), /headSha/);
  assert.throws(() => check('const deps = { ["try" + "RawText"]: read }'), /tryRawText/);
  assert.throws(() => check('const prefix = "load"; api[prefix + "AclFilesAt"]()'), /loadAclFilesAt/);
  assert.throws(() => check('gateway["fetchFacet" + "Blob"](input)'));
  assert.throws(() => check('fetch(`/repos/${repo}/contents/${path}`)'));
});

test("SEC-29: web routes and repository writer contain no direct GitHub content or ACL calls", () => {
  const forbidden = /(?:@\/lib\/github(?:["']|$)|loadRepo|rawText|headSha|createMultiFileCommit|seedEmptyRepoFiles|compareAndSwapBranch|readTokenForRepo|writeTokenForRepo)/;
  for (const [file, source] of sources) {
    assert.doesNotMatch(source, forbidden, file);
    assert.doesNotMatch(source, /\/repos\/[^\s"'`]*?\/contents\b|\/git\/blobs\b/, file);
    if (!modules.has(file)) assert.doesNotMatch(source, /\b(?:rawText|rawBlobText|tryRawText|fetchFacetBlob)\b/, file);
  }
  const writer = "lib/server/repo-write.ts";
  assert.doesNotMatch(read(writer), forbidden, writer);
  checkReaderBoundary(writer, parseModule(writer));
});
