// YAML parsing for .permissions and .org/ files (server only), with line numbers.
import { parseIdentities } from "./identities.ts";
import { LineCounter, parseDocument, isMap, isScalar, isSeq, type YAMLMap } from "yaml";
import type { DirectoryEntry, GrantRule, PermFile, Role, Scope, SymlinkPolicy } from "./acl.ts";

const ROLES = new Set(["read", "write", "admin"]);

function lineOf(lc: LineCounter, node: unknown): number | undefined {
  const range = (node as { range?: [number, number, number] } | null)?.range;
  return range ? lc.linePos(range[0]).line : undefined;
}

function findPair(map: YAMLMap | null | undefined, key: string) {
  return map?.items.find((p) => isScalar(p.key) && p.key.value === key);
}

function readScope(map: YAMLMap, lc: LineCounter, label: string, errors: string[]): Scope {
  const inheritPair = findPair(map, "inherit");
  const inherit = inheritPair && isScalar(inheritPair.value) ? inheritPair.value.value !== false : true;
  const pushMode = findPair(map, "push_mode");
  const history = findPair(map, "history_on_grant");
  const grantsPair = findPair(map, "grants");
  const grants: GrantRule[] = [];
  if (grantsPair && isMap(grantsPair.value)) {
    for (const item of grantsPair.value.items) {
      const principal = isScalar(item.key) ? String(item.key.value) : "";
      const role = isScalar(item.value) ? String(item.value.value) : "";
      if (!ROLES.has(role)) {
        errors.push(`${label}: unknown role "${role}" for ${principal}`);
        continue;
      }
      grants.push({ principal, role: role as Role, line: lineOf(lc, item.key) ?? 0 });
    }
  }
  const secretsPair = findPair(map, "secrets");
  let secrets_ci: string[] | undefined;
  if (secretsPair && isMap(secretsPair.value)) {
    const ci = findPair(secretsPair.value, "ci");
    if (ci && isSeq(ci.value)) {
      secrets_ci = ci.value.items.map((item) => isScalar(item) ? String(item.value) : "").filter(Boolean);
    }
  }
  if (secretsPair && !secrets_ci && !(isMap(secretsPair.value) && !secretsPair.value.items.length)) {
    errors.push(`${label}: secrets must hold a "ci" list`);
  }
  return {
    inherit,
    inheritLine: inheritPair ? lineOf(lc, inheritPair.key) : undefined,
    pushMode: pushMode && isScalar(pushMode.value) ? (pushMode.value.value as Scope["pushMode"]) : undefined,
    historyOnGrant: history && isScalar(history.value) ? (history.value.value as Scope["historyOnGrant"]) : undefined,
    grants,
    ...(secrets_ci ? { secrets_ci } : {}),
  };
}

/** `symlinks:` (ADR-029), with the refusals of server/crates/acl/src/parse.rs: a null, unknown or
 * misplaced value is an error, never a silent default. */
function readSymlinks(root: YAMLMap, dir: string, version: number, errors: string[]): SymlinkPolicy | undefined {
  const pair = findPair(root, "symlinks");
  if (!pair) return undefined;
  const value = isScalar(pair.value) ? pair.value.value : null;
  if (dir !== "") errors.push("symlinks is only allowed in the root .permissions: it applies to the whole repository");
  else if (version !== 2) errors.push("symlinks requires version: 2");
  else if (value === "forbid" || value === "intra-facet") return value;
  else errors.push("symlinks must be forbid or intra-facet");
  return undefined;
}

export function parsePermissions(dir: string, path: string, text: string): PermFile {
  const lc = new LineCounter();
  const doc = parseDocument(text, { lineCounter: lc });
  const errors = doc.errors.map((e) => e.message);
  const root = isMap(doc.contents) ? doc.contents : null;
  const empty: Scope = { inherit: true, grants: [] };
  if (!root) return { dir, path, version: 0, folder: empty, files: {}, errors: [...errors, "empty or invalid YAML document"], text };

  const versionPair = findPair(root, "version");
  const version = versionPair && isScalar(versionPair.value) ? Number(versionPair.value.value) : 0;
  if (version !== 1 && version !== 2) errors.push(`invalid version: ${version}`);

  const folder = readScope(root, lc, "folder", errors);
  const files: Record<string, Scope> = {};
  const filesPair = findPair(root, "files");
  if (filesPair) {
    if (version !== 2) errors.push("files: requires version: 2");
    if (isMap(filesPair.value)) {
      for (const item of filesPair.value.items) {
        const name = isScalar(item.key) ? String(item.key.value) : "";
        if (!isMap(item.value)) {
          errors.push(`files["${name}"] must be an object`);
          continue;
        }
        files[name] = { ...readScope(item.value, lc, `files["${name}"]`, errors), line: lineOf(lc, item.key) };
      }
    }
  }
  const symlinks = readSymlinks(root, dir, version, errors);
  return { dir, path, version, folder, files, ...(symlinks ? { symlinks } : {}), errors, text };
}

export function parseList(text: string, key: string): string[] {
  const value = parseDocument(text).toJS()?.[key];
  return Array.isArray(value) ? value.map(String) : [];
}

/** Entries of the directory (`.org/identities.yaml`, or legacy `.org/users.yaml`) with the fields
 * that bind a name to a signed-in identity. */
export function parseDirectory(text: string): DirectoryEntry[] {
  return parseIdentities(text).map(({ name, type, iss, sub, email, owner }) => ({ name, type, iss, sub, email, owner }));
}

