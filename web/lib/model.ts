// Builds the model (tree + .permissions + .org/) from a list of paths
// and a read function: GitHub in production, disk in tests.
import type { Entry, PermFile, RepoModel } from "./acl.ts";
import { parentDir, rootAdmins } from "./acl.ts";
import { IDENTITIES_PATH, USERS_PATH } from "./identities.ts";
import { parseDirectory, parseList, parsePermissions } from "./parse.ts";

/** The files were read, but no model can be built from them. Reading the same commit again gives the same answer. */
export class UnreadableModelError extends Error {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "UnreadableModelError";
  }
}

/** Most mistakes are reported in the model. Some YAML, such as an undefined alias, makes the parser throw. */
function parsed<T>(path: string, parse: () => T): T {
  try {
    return parse();
  } catch (cause) {
    throw new UnreadableModelError(`${path} can't be read: ${(cause as Error).message}`, { cause });
  }
}

export async function buildModel(entries: Entry[], read: (path: string) => Promise<string>): Promise<RepoModel> {
  const all: Entry[] = [{ path: "", type: "dir" }, ...entries.filter((e) => e.path !== "")];
  const files = all.filter((e) => e.type === "file").map((e) => e.path);

  const permPaths = files.filter((p) => p === ".permissions" || p.endsWith("/.permissions"));
  const groupPaths = files.filter((p) => /^\.org\/groups\/[^/]+\.ya?ml$/.test(p));
  // The directory: .org/identities.yaml, or the legacy .org/users.yaml (same rule as the gateway).
  const directoryPath = files.includes(IDENTITIES_PATH) ? IDENTITIES_PATH : files.includes(USERS_PATH) ? USERS_PATH : null;

  const [permTexts, groupTexts, usersText] = await Promise.all([
    Promise.all(permPaths.map(read)),
    Promise.all(groupPaths.map(read)),
    directoryPath ? read(directoryPath) : Promise.resolve(""),
  ]);

  const perms: Record<string, PermFile> = {};
  permPaths.forEach((p, i) => {
    const dir = parentDir(p);
    perms[dir] = parsed(p, () => parsePermissions(dir, p, permTexts[i]));
  });
  // Orphan entry check (guardrail #7 in the spec).
  const fileSet = new Set(files);
  for (const p of Object.values(perms)) {
    for (const name of Object.keys(p.files)) {
      const full = p.dir ? `${p.dir}/${name}` : name;
      if (!fileSet.has(full)) p.errors.push(`orphan entry files["${name}"]: ${full} does not exist`);
    }
  }

  const groups: Record<string, string[]> = {};
  groupPaths.forEach((p, i) => {
    groups[p.replace(/^\.org\/groups\//, "").replace(/\.ya?ml$/, "")] = parsed(p, () => parseList(groupTexts[i], "members"));
  });

  const directory = parsed(directoryPath ?? IDENTITIES_PATH, () => parseDirectory(usersText));
  return { entries: all, perms, org: { admins: rootAdmins(perms[""], groups, directory), groups, directory, directoryPath } };
}
