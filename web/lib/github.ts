// Lecture d'un dépôt GitHub pour l'explorateur des droits (serveur uniquement).
// Le dépôt, la branche et un jeton d'installation en lecture seule (`contents: read`) sont fournis
// par l'appelant, après vérification que le dépôt appartient à l'organisation active.
// Le modèle est gardé en mémoire par (dépôt, commit) : un commit ne change pas.
import type { Entry, RepoModel } from "./acl.ts";
import { buildModel } from "./model.ts";

export type RepoSource = { apiUrl: string; owner: string; name: string; branch: string; token: string };

const MODEL_CACHE_MAX = 50;
const models = new Map<string, RepoModel>();

const headers = (token: string, accept = "application/vnd.github+json"): HeadersInit => ({
  Accept: accept,
  "X-GitHub-Api-Version": "2022-11-28",
  "User-Agent": "gitfacet-web",
  Authorization: `token ${token}`,
});

const base = (s: RepoSource) =>
  `${s.apiUrl.replace(/\/+$/, "")}/repos/${encodeURIComponent(s.owner)}/${encodeURIComponent(s.name)}`;

async function headSha(s: RepoSource): Promise<string> {
  const res = await fetch(`${base(s)}/commits/${encodeURIComponent(s.branch)}`, {
    headers: headers(s.token, "application/vnd.github.sha"),
    cache: "no-store",
  });
  if (!res.ok) throw new Error(`Impossible de lire la branche ${s.branch} (${res.status})`);
  const sha = (await res.text()).trim();
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error("Réponse inattendue de GitHub");
  return sha;
}

async function tree(s: RepoSource, sha: string): Promise<Entry[]> {
  const res = await fetch(`${base(s)}/git/trees/${sha}?recursive=1`, { headers: headers(s.token), cache: "no-store" });
  if (!res.ok) throw new Error(`API GitHub : ${res.status}`);
  const body = (await res.json()) as { truncated: boolean; tree: { path: string; type: string }[] };
  if (body.truncated) throw new Error("Arbre tronqué par GitHub (> 100 000 entrées) : parcours par sous-arbre non implémenté");
  return body.tree
    .filter((t) => t.type === "blob" || t.type === "tree")
    .map((t) => ({ path: t.path, type: t.type === "tree" ? "dir" : "file" }));
}

/** Contenu brut d'un fichier au commit `sha`. */
export async function rawText(s: RepoSource, sha: string, path: string): Promise<string> {
  const encoded = path.split("/").map(encodeURIComponent).join("/");
  const res = await fetch(`${base(s)}/contents/${encoded}?ref=${sha}`, {
    headers: headers(s.token, "application/vnd.github.raw+json"),
    cache: "no-store",
  });
  if (!res.ok) throw new Error(`Lecture de ${path} impossible (${res.status})`);
  return res.text();
}

export async function loadRepo(s: RepoSource): Promise<{ sha: string; model: RepoModel }> {
  const sha = await headSha(s);
  const key = `${s.owner}/${s.name}@${sha}`;
  let model = models.get(key);
  if (!model) {
    model = await buildModel(await tree(s, sha), (p) => rawText(s, sha, p));
    models.set(key, model);
    while (models.size > MODEL_CACHE_MAX) models.delete(models.keys().next().value as string);
  }
  return { sha, model };
}
