// Lecture du dépôt de test sur GitHub (serveur uniquement).
//
// Coût par affichage :
//  - 1 lecture de la ref `main` via le protocole Git smart-HTTP (hors quota de l'API REST), revalidée toutes les 30 s ;
//  - l'arbre récursif (API REST) et les contenus (raw.githubusercontent.com) sont indexés par SHA de commit,
//    donc immuables : mis en cache sans expiration. Un nouvel appel API n'a lieu qu'après un push.
import type { Entry, RepoModel } from "./acl.ts";
import { buildModel } from "./model.ts";

export const REPO = { owner: "etdej", name: "git-acl-demo", branch: "main" } as const;
export const REPO_URL = `https://github.com/${REPO.owner}/${REPO.name}`;

const apiHeaders = (): HeadersInit => ({
  Accept: "application/vnd.github+json",
  "X-GitHub-Api-Version": "2022-11-28",
  ...(process.env.GITHUB_TOKEN ? { Authorization: `Bearer ${process.env.GITHUB_TOKEN}` } : {}),
});

async function headSha(): Promise<string> {
  const res = await fetch(`${REPO_URL}.git/info/refs?service=git-upload-pack`, { next: { revalidate: 30 } });
  if (res.ok) {
    const m = (await res.text()).match(new RegExp(`([0-9a-f]{40}) refs/heads/${REPO.branch}\\n`));
    if (m) return m[1];
  }
  // Repli : API REST.
  const api = await fetch(`https://api.github.com/repos/${REPO.owner}/${REPO.name}/commits/${REPO.branch}`, {
    headers: { ...apiHeaders(), Accept: "application/vnd.github.sha" },
    next: { revalidate: 30 },
  });
  if (!api.ok) throw new Error(`Impossible de lire ${REPO.branch} (${api.status})`);
  return (await api.text()).trim();
}

async function tree(sha: string): Promise<Entry[]> {
  const res = await fetch(`https://api.github.com/repos/${REPO.owner}/${REPO.name}/git/trees/${sha}?recursive=1`, {
    headers: apiHeaders(),
    cache: "force-cache",
  });
  if (!res.ok) throw new Error(`API GitHub : ${res.status} ${res.statusText} (quota anonyme : 60 requêtes/h par IP)`);
  const body = (await res.json()) as { truncated: boolean; tree: { path: string; type: string }[] };
  if (body.truncated) throw new Error("Arbre tronqué par GitHub (> 100 000 entrées) : parcours par sous-arbre non implémenté");
  return body.tree
    .filter((t) => t.type === "blob" || t.type === "tree")
    .map((t) => ({ path: t.path, type: t.type === "tree" ? "dir" : "file" }));
}

export async function rawText(sha: string, path: string): Promise<string> {
  const res = await fetch(`https://raw.githubusercontent.com/${REPO.owner}/${REPO.name}/${sha}/${path}`, { cache: "force-cache" });
  if (!res.ok) throw new Error(`Lecture de ${path} impossible (${res.status})`);
  return res.text();
}

export async function loadRepo(): Promise<{ sha: string; model: RepoModel }> {
  const sha = await headSha();
  const model = await buildModel(await tree(sha), (p) => rawText(sha, p));
  return { sha, model };
}
