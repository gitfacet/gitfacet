// The ACL parity repository shared with server/crates/acl/tests/compile.rs. Its rules are stored as
// `.permissions.fixture`: GitFacet would enforce a tracked `.permissions` as a real rule of this
// repository. Both helpers speak the paths of the repository the fixture stands for.
import fs from "node:fs";
import path from "node:path";

const ROOT = path.join(import.meta.dirname, "../../../server/crates/acl/tests/fixtures/acl-parity");
const STORED = /(^|\/)\.permissions\.fixture$/;
const RULES = /(^|\/)\.permissions$/;

export function parityEntries(dir = ""): { path: string; type: "file" | "dir"; size?: number; sha?: string }[] {
  return fs.readdirSync(path.join(ROOT, dir), { withFileTypes: true }).flatMap((entry) => {
    const p = dir ? `${dir}/${entry.name}` : entry.name;
    return entry.isDirectory()
      ? [{ path: p, type: "dir" as const }, ...parityEntries(p)]
      : [{ path: p.replace(STORED, "$1.permissions"), type: "file" as const }];
  });
}

export function readParityFile(p: string): string {
  return fs.readFileSync(path.join(ROOT, p.replace(RULES, "$1.permissions.fixture")), "utf8");
}
