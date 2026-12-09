> **Document archivé le 9 décembre 2026 — ne fait plus foi.** Plan exécuté (étapes 0 à 6, lecture filtrée dans `server/`). État courant : [`server/README.md`](../../server/README.md) et [`docs/architecture-modules.md`](../architecture-modules.md). Index : [`docs/archive/README.md`](README.md).

# Plan — Passerelle Rust devant `josh-proxy` (fetch d'abord)

> **Changement par rapport à `architecture.md`.** Ce document prévoyait d'embarquer `josh-core` comme bibliothèque. Ici on fait tourner **`josh-proxy` tel quel** et on met devant notre service Rust. C'est lui qui calcule le filtre de chaque utilisateur. `architecture.md` est à mettre à jour une fois ce choix validé.

> **État (2026-12-09) : étapes 0 à 6 implémentées dans [`server/`](../../server/README.md).** Résultats de l'étape 0 sur josh-proxy 26.12.4 :
> - `::**/.permissions` attrape aussi le `.permissions` racine : `ACL_FILTER = :[::**/.permissions,::.org/]`.
> - `:/` (tout), `:exclude[::a/,::b]` (plusieurs chemins), la ré-inclusion `:[:/:exclude[::users/],::users/alice/]` et `::d/fichier` fonctionnent, dans l'URL et sans échappement.
> - Rien de caché n'apparaît dans `git log --all --stat`.
> - Un upstream public n'a besoin d'aucune auth ; pour un privé, la passerelle envoie `GITACL_UPSTREAM_TOKEN` à Josh.
>
> Pas encore testé : révocation suivie d'un `pull` (il faudrait pousser sur le dépôt de démo), upstream privé.

## 1. Architecture cible

```text
git client ──HTTPS──► git-acl (Rust)                  ──HTTP local──► josh-proxy ──► GitHub
                      1. authentifie → user_id
                      2. charge les ACL (cache par tree id)
                      3. filtre = compile(acl, user_id)
                      4. réécrit /repo.git → /repo.git:<filtre>.git
                      5. remplace l'auth client par le token GitHub
                      6. stream la réponse de josh au client
```

- Le client a toujours la même URL : `https://git.my-company.com/repo.git`. Le filtre n'apparaît jamais côté client.
- `josh-proxy` tourne **dans le même conteneur** (ou en sidecar) et n'écoute que sur `127.0.0.1`. C'est le garde-fou n° 6 : personne ne peut appeler Josh avec son propre filtre.
- Le service Rust ne connaît pas Git en profondeur pour le fetch : il fait proxy HTTP et compile un filtre.

## 2. Périmètre

| Dans ce plan | Plus tard |
|---|---|
| `git clone` / `git fetch` / `git pull` (`git-upload-pack`) | `git push` (`git-receive-pack` + garde-fous `pre-receive`) |
| Filtre statique calculé sur les ACL de `HEAD` | `history_on_grant: none` exact (`:rev(...)`, `birth_commit`) |
| Auth simple (nom d'utilisateur Basic, non vérifié) | Auth Google Workspace (OAuth) |

Tant que le push n'est pas fait, la passerelle répond **`403`** sur `git-receive-pack`.

## 3. Étapes

### Étape 0 — Vérifier Josh à la main (½ jour)

Sur `examples/company-repo` poussé dans un repo GitHub de test, avec `josh-proxy` en local :

- [ ] Un clone avec un filtre long dans l'URL fonctionne (composition + `:exclude`, sans espaces). Mesurer la longueur max acceptée.
- [ ] `::**/.permissions` attrape aussi le `.permissions` **racine**. Sinon on ajoute `::.permissions` dans la composition.
- [ ] `:[::hr/:exclude[::hr/private/],::skills/]` donne bien `hr/` sans `hr/private/`, **y compris dans `git log --all --stat`**.
- [ ] Comment `josh-proxy` transmet l'auth à GitHub (identifiants du client relayés ou non). Ça décide de l'étape 4.

### Étape 1 — Crate `acl` : modèle + parsing (1–2 jours)

Port Rust de `web/lib/model.ts`, `parse.ts` et `acl.ts`. Pas d'I/O dans cette crate.

- `model.rs` : `Role`, `PermFile` (v1/v2, `files:`), `Org` (admins, groupes).
- `parse.rs` : YAML → modèle, avec **rejet des clés inconnues** (`#[serde(deny_unknown_fields)]`), validation de la clé `files` (pas de `/`, pas de glob, pas `.permissions`).
- `resolve.rs` : `role(user, path)` selon l'algorithme de `permissions-spec.md` §2.
- Tests : reprendre les cas de `web/lib/acl.test.ts` comme fixtures partagées (les deux implémentations doivent donner les mêmes résultats).

### Étape 2 — `compile(acl, user) -> String` (1–2 jours)

Produit le filtre Josh d'un utilisateur. **N'a pas besoin de la liste des fichiers** : seulement des `.permissions` et de `.org/`.

Règles de compilation :
1. Super-admin → `:/` (tout le repo).
2. Pour chaque dossier `D` qui a un `.permissions`, calculer le rôle de l'utilisateur sur `D`.
3. Garder les dossiers **visibles maximaux** (visibles alors que le parent ne l'est pas) → `::D/`.
4. Sous un dossier visible, chaque sous-dossier à `.permissions` qui devient invisible → `:exclude[::D/S/]`.
5. Fichiers de `files:` : invisible dans un dossier visible → `:exclude[::D/f]` ; visible dans un dossier invisible → `::D/f`.
6. Un dossier redevenu visible sous un dossier exclu (ex. `users/alice/` sous `users/`) → nouvel élément `::D/S/T/` dans la composition.
7. Rien de visible → pas de filtre, la passerelle répond `403` (ou un repo vide, à trancher).
8. Sortie **déterministe** : chemins triés, sans espaces. Le même ACL donne toujours le même filtre, sinon Josh recalcule tout et les SHAs changent chez le client.

Exemple attendu (claire, `@hr`) :
```
:[::hr/:exclude[::hr/private/],::skills/]
```

Tests : un test « golden » par utilisateur du repo d'exemple (filtre attendu en texte).

### Étape 3 — Chargement des ACL (1 jour)

- La passerelle récupère **ses propres** ACL via Josh, avec son token de service :
  ```
  /repo.git:[::.permissions,::**/.permissions,::.org/].git
  ```
  Ça donne un petit repo qui ne contient que les règles. Fetch avec `gix` (ou `git2`) dans `/tmp`.
- Clé de cache = **tree id** de `HEAD` de ce repo filtré. Il ne change que quand une règle ou un groupe change.
- Cache en mémoire : `tree_id → Acl parsé` et `(tree_id, user) → filtre`.
- Rafraîchissement : à chaque requête `info/refs` (fetch incrémental, quelques ms quand rien n'a bougé), ou au plus toutes les N secondes.
- Un `.permissions` invalide sur `main` ne doit jamais ouvrir l'accès : en cas d'erreur de parsing, on garde le dernier ACL valide et on logue fort (et la passerelle refuse si aucun ACL valide n'existe).

### Étape 4 — Passerelle HTTP (2–3 jours)

Stack : `tokio` + `axum` côté serveur, `hyper`/`reqwest` en client vers Josh, corps **streamés** (pas de buffer du packfile).

Routes :

| Requête client | Action |
|---|---|
| `GET /{repo}.git/info/refs?service=git-upload-pack` | proxy vers `/{repo}.git:{filtre}.git/info/refs?...` |
| `POST /{repo}.git/git-upload-pack` | proxy vers `/{repo}.git:{filtre}.git/git-upload-pack` |
| `*/git-receive-pack` | `403` (push pas encore supporté) |
| tout le reste (`/info/lfs`, chemins avec `:` déjà présent, etc.) | `404` |

Points d'attention :
- **Refuser toute URL client qui contient déjà un filtre** (`:` après `.git`) : l'utilisateur ne choisit jamais son filtre.
- Recopier les en-têtes Git utiles (`Git-Protocol` pour le protocole v2, `Content-Type`, `Content-Encoding: gzip`) et rien d'autre.
- Retirer l'en-tête `Authorization` du client et mettre celui du token GitHub (selon le résultat de l'étape 0).
- `info/refs` et `git-upload-pack` sont deux requêtes HTTP séparées. Si les ACL changent entre les deux, les filtres diffèrent : on laisse le client échouer et réessayer (rare, acceptable pour le MVP).

### Étape 5 — Auth MVP (½ jour)

- `Authorization: Basic` : l'`user_id` est le **nom d'utilisateur**, le mot de passe n'est pas vérifié. Réservé à un réseau de confiance.
- L'`user_id` doit correspondre aux logins de `.org/groups/*.yaml`.
- Remplacée plus tard par OAuth Google Workspace (`roadmap.md` Phase 1) sans toucher au reste.

### Étape 6 — Tests de bout en bout (1–2 jours)

`docker compose` : `git-acl` + `josh-proxy` + un repo de test (GitHub de test, ou serveur `git http-backend` local comme upstream).

Pour chaque utilisateur du repo d'exemple :
- [ ] `git clone` réussit et l'arbre contient exactement les chemins attendus.
- [ ] `git log --all --stat` ne mentionne aucun chemin caché.
- [ ] Changer un `.permissions` sur l'upstream (révoquer `hr/` pour claire) puis `git pull` : `hr/` disparaît.
- [ ] `git push` → `403`.
- [ ] URL avec filtre forgé (`/repo.git:/.git`) → refusée.
- [ ] Appel direct à `josh-proxy` depuis l'extérieur du conteneur → impossible.

## 4. Limite connue : l'historique avant un partage

Le filtre statique applique les règles de `HEAD` à **tout** l'historique. Conséquences :
- **Révocation :** correcte. Le chemin disparaît du présent et du passé.
- **Partage :** le nouvel utilisateur voit **tout l'historique passé** du chemin partagé. C'est le comportement `history_on_grant: full`, alors que le défaut de la spec est `none`.

Pour respecter `none`, il faut l'étape suivante : index des epochs, calcul de `birth_commit(u, P)`, et filtre `:~(history="no-splice")[:rev(<=prev:empty)[...]]` (`permissions-spec.md` §6). Piste alternative à tester : `:hook=` avec des git notes par utilisateur.

**À décider avant de mettre de vrais utilisateurs dessus :** soit on livre le MVP en documentant que tout se comporte comme `full`, soit on bloque les partages en `none` tant que `:rev` n'est pas fait.

## 5. Arborescence proposée

```text
server/
  Cargo.toml              # workspace
  crates/
    acl/                  # étapes 1–2 : modèle, parse, resolve, compile (pur, sans I/O)
    gateway/              # étapes 3–5 : chargement ACL, proxy HTTP, auth
  tests/e2e/              # étape 6 : docker compose + scénarios
```

## 6. Estimation

≈ 8 à 11 jours pour le fetch filtré de bout en bout, sans le push ni `history_on_grant: none`.
