# git-acl — serveur (Rust)

Passerelle Git Smart HTTP devant [`josh-proxy`](https://josh-project.dev). Pour chaque requête de fetch, elle identifie l'utilisateur, compile ses droits (`.permissions` + `.org/`) en filtre Josh, puis relaie la requête vers `josh-proxy` avec ce filtre. Plan et limites : [`docs/plan-passerelle-fetch.md`](../docs/plan-passerelle-fetch.md).

```text
git client ──► git-acl-gateway ──(URL + filtre)──► josh-proxy (127.0.0.1) ──► GitHub
```

| Crate | Rôle |
|---|---|
| `crates/acl` | Parsing strict, résolution des rôles, `Acl::compile(user)` → filtre Josh. Pur, sans I/O. |
| `crates/gateway` | Binaire `git-acl-gateway` : auth, chargement des règles via Josh (cache par tree id), proxy HTTP streamé. |

## Lancer en local

```bash
josh-proxy --remote=https://github.com --local=/tmp/josh-cache --port 8000
```

```bash
GITACL_REPO=etdej/git-acl-demo cargo run -p git-acl-gateway
```

```bash
git clone http://claire:x@127.0.0.1:8080/etdej/git-acl-demo.git
```

## Configuration

| Variable | Défaut | Rôle |
|---|---|---|
| `GITACL_REPO` | — (obligatoire) | Dépôt chez l'upstream de Josh, ex. `etdej/git-acl-demo`. Seul ce chemin est servi. |
| `GITACL_JOSH_URL` | `http://127.0.0.1:8000` | josh-proxy. **Ne doit être joignable que par la passerelle.** |
| `GITACL_LISTEN` | `0.0.0.0:8080` | Adresse d'écoute. |
| `GITACL_BRANCH` | `main` | Branche qui porte les règles. |
| `GITACL_STATE_DIR` | `$TMPDIR/git-acl` | Dépôt nu local des règles. |
| `GITACL_ACL_TTL_SECS` | `5` | Âge max des règles en cache. |
| `GITACL_UPSTREAM_TOKEN` / `GITACL_UPSTREAM_USER` | — / `x-access-token` | Identifiants envoyés à Josh pour un upstream privé. |

## Comportement

- **Identité (MVP) :** le nom d'utilisateur de `Authorization: Basic`. **Le mot de passe n'est pas vérifié** : n'importe qui peut se faire passer pour n'importe qui. À n'exposer que sur un réseau de confiance tant que l'auth Google n'est pas là.
- `info/refs?service=git-upload-pack` et `git-upload-pack` sont relayés. Le push répond `403`. Toute URL qui contient déjà un filtre répond `404`.
- Utilisateur sans aucun droit : `403`. Règles invalides sur `main` : on garde les dernières règles valides ; sans elles, `503`.
- `GET /ready` : `200` quand les règles sont chargées.

## Tests

```bash
cargo test
```

```bash
./tests/e2e.sh
```

`e2e.sh` demande un `josh-proxy` lancé sur `:8000` (voir plus haut). Il clone `etdej/git-acl-demo` sous chaque utilisateur et vérifie l'arbre, l'historique et les refus.
