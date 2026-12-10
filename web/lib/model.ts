// Construit le modèle (arbre + .permissions + .org/) à partir d'une liste de chemins
// et d'une fonction de lecture : GitHub en production, le disque dans les tests.
import type { Entry, PermFile, RepoModel } from "./acl.ts";
import { parentDir } from "./acl.ts";
import { parseAdmins, parseDirectory, parseList, parsePermissions } from "./parse.ts";

export async function buildModel(entries: Entry[], read: (path: string) => Promise<string>): Promise<RepoModel> {
  const all: Entry[] = [{ path: "", type: "dir" }, ...entries.filter((e) => e.path !== "")];
  const files = all.filter((e) => e.type === "file").map((e) => e.path);

  const permPaths = files.filter((p) => p === ".permissions" || p.endsWith("/.permissions"));
  const groupPaths = files.filter((p) => /^\.org\/groups\/[^/]+\.ya?ml$/.test(p));
  const hasUsers = files.includes(".org/users.yaml");

  const [permTexts, groupTexts, usersText] = await Promise.all([
    Promise.all(permPaths.map(read)),
    Promise.all(groupPaths.map(read)),
    hasUsers ? read(".org/users.yaml") : Promise.resolve(""),
  ]);

  const perms: Record<string, PermFile> = {};
  permPaths.forEach((p, i) => {
    const dir = parentDir(p);
    perms[dir] = parsePermissions(dir, p, permTexts[i]);
  });
  // Contrôle d'entrées orphelines (garde-fou n° 7 de la spec).
  const fileSet = new Set(files);
  for (const p of Object.values(perms)) {
    for (const name of Object.keys(p.files)) {
      const full = p.dir ? `${p.dir}/${name}` : name;
      if (!fileSet.has(full)) p.errors.push(`orphan entry files["${name}"]: ${full} does not exist`);
    }
  }

  const groups: Record<string, string[]> = {};
  groupPaths.forEach((p, i) => {
    groups[p.replace(/^\.org\/groups\//, "").replace(/\.ya?ml$/, "")] = parseList(groupTexts[i], "members");
  });

  return { entries: all, perms, org: { admins: parseAdmins(usersText), groups, directory: parseDirectory(usersText) } };
}
