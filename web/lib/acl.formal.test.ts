// The same versioned Lean cases run against server/crates/acl in lean_conformance.rs.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { parseDocument } from "yaml";
import { directoryName, isService, resolve, visibilityMap, type EntryType, type RoleOrNone, type Visibility } from "./acl.ts";
import { buildModel } from "./model.ts";

interface PathCheck {
  id: string;
  user: string;
  path: string;
  kind: EntryType;
}

interface Scenario {
  id: string;
  files: Record<string, string>;
  repo_admins: string[];
  role_checks: (PathCheck & { expected_role: RoleOrNone })[];
  visibility_checks: (PathCheck & { entries: [string, EntryType][]; expected_visibility: Visibility })[];
  directory_checks: {
    id: string;
    issuer: string;
    subject: string;
    email: string | null;
    machine: boolean;
    expected: { status: "bound" | "pending" | "name_taken"; name: string } | { status: "unlisted" };
  }[];
}

const file = new URL("../../formal/vectors/acl_conformance.json", import.meta.url);
const vectors: { schema_version: number; scenarios: Scenario[] } = JSON.parse(readFileSync(file, "utf8"));
assert.equal(vectors.schema_version, 1, "unsupported ACL vector schema");
assert.equal(vectors.scenarios.length, 5);
assert.equal(vectors.scenarios.reduce((n, s) => n + s.role_checks.length + s.visibility_checks.length + s.directory_checks.length, 0), 45);

for (const s of vectors.scenarios) {
  test(`Lean ACL parity: ${s.id}`, async () => {
    // buildModel also checks for orphan files: include the content paths named in the probes.
    const paths = new Map<string, EntryType>();
    for (const [path, text] of Object.entries(s.files)) {
      assert.deepEqual(parseDocument(text).errors, [], path);
      paths.set(path, "file");
    }
    for (const c of s.role_checks) paths.set(c.path, c.kind);
    for (const c of s.visibility_checks) for (const [path, type] of c.entries) paths.set(path, type);
    const model = await buildModel(Array.from(paths, ([path, type]) => ({ path, type })), async (path) => s.files[path]);
    for (const p of Object.values(model.perms)) assert.deepEqual(p.errors, [], p.path);
    assert.deepEqual(model.org.admins, s.repo_admins);

    for (const c of s.role_checks) {
      assert.equal(resolve(model, c.user, c.path, c.kind).role, c.expected_role, c.id);
    }
    for (const c of s.visibility_checks) {
      // Only this probe's tree may contribute a traversable descendant.
      const entries = c.entries.map(([path, type]) => ({ path, type }));
      if (!entries.some((e) => e.path === c.path)) entries.push({ path: c.path, type: c.kind });
      const login = model.org.directory?.find((e) => e.name === c.user)?.name ?? "";
      const view = visibilityMap({ ...model, entries }, login);
      assert.equal(view.get(c.path)?.vis, c.expected_visibility, c.id);
    }
    for (const c of s.directory_checks) {
      // directoryName is the human-only projection of the gateway's resolution.
      const result = directoryName(model.org, c.subject, c.email ? [c.email] : [], c.issuer, c.machine);
      const expected = c.expected;
      if (c.machine && expected.status === "bound") assert.ok(isService(model.org, expected.name), c.id);
      const human = !c.machine && (expected.status === "bound" || expected.status === "pending");
      assert.equal(result, human ? expected.name : null, c.id);
    }
  });
}

test("a machine subject cannot claim a pending email binding", () => {
  const org = { admins: [], groups: {}, directory: [{ name: "bob", email: "bob@example.test" }] };
  assert.equal(directoryName(org, "mch_ci", ["bob@example.test"]), null);
});
