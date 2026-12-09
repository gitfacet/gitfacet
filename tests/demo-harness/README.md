# Harnais E2E GitFacet / git-acl

Le harnais encapsule le dépôt de test (`etdej/git-acl-demo`) dans un Docker `upstream` à gauche + un `josh-proxy` durci, branche le binaire proxy (`server/` Rust `git-acl-gateway` par défaut, ou tout proxy via `--proxy-cmd` / `--proxy-url`) au milieu, puis exécute de vrais clients `git` depuis la droite.

```text
upstream Docker (/private/demo.git) <── josh-proxy (durci) <── git-acl-gateway (Rust / proxy) <── client Git (alice, bob, …)
            [ GAUCHE ]                                                  [ MILIEU ]                          [ DROITE ]
```

Le dépôt de démonstration est téléchargé une seule fois par `run.sh up` dans `tests/demo-harness/.cache/demo-${DEMO_REPO_REF}.bundle`. Les réinitialisations suivantes clonent ce bundle local dans le dépôt bare du conteneur et ne contactent pas GitHub.

## Contrat injecté au proxy

| Variable | Valeur | Usage |
| --- | --- | --- |
| `PORT` / `GITACL_LISTEN` | port libre local | écoute HTTP du proxy |
| `IDENTITY_PROVIDER` | `dev` | identités de test (`alice`, `bob`, … ; clients envoyés en `Basic <user>:<user>`) |
| `UPSTREAM_PROVIDER` | `http-token` | upstream HTTP avec Basic Auth service |
| `UPSTREAM_REPO_URL` | `http://127.0.0.1:<port>/private/demo.git` | dépôt upstream Docker |
| `UPSTREAM_TOKEN` / `GITACL_UPSTREAM_TOKEN` | `test-upstream-token` | jeton du compte service upstream (`svc`) |
| `JOSH_URL` / `GITACL_JOSH_URL` | `http://127.0.0.1:<port>` | `josh-proxy` durci dans Docker |
| `REPO_NAME` / `GITACL_REPO` | `demo` / `private/demo` | nom logique / chemin amont du dépôt |

## Utilisation

```bash
# Préparer le bundle, construire et démarrer upstream + josh-proxy
./tests/demo-harness/run.sh up

# Tester la passerelle Rust server/ (défaut : compile et lance git-acl-gateway)
./tests/demo-harness/run.sh test 01 02 04
./tests/demo-harness/run.sh test --gateway

# Tester un autre binaire proxy en le laissant au harnais
./tests/demo-harness/run.sh test --proxy-cmd 'path/to/gitfacet-proxy' 01 03

# Tester un proxy déjà démarré
PROXY_URL=http://127.0.0.1:8080/private/demo.git ./tests/demo-harness/run.sh test
./tests/demo-harness/run.sh test --proxy-url http://127.0.0.1:8080/demo.git 02 05

./tests/demo-harness/run.sh inspect       # HEAD, branches, historique et arborescence du repo amont
./tests/demo-harness/run.sh reset         # restaurer le bundle et afficher HEAD
./tests/demo-harness/run.sh self-test     # Docker réel + passthrough_stub.py
./tests/demo-harness/run.sh down          # arrêter et supprimer les volumes
./tests/demo-harness/run.sh down --purge-cache
```

Avec `--gateway` (défaut) ou `--proxy-cmd` / `PROXY_CMD`, le harnais réserve le port, démarre le binaire avec le contrat ci-dessus, attend `/ready` ou `/healthz` pendant 15 secondes et affiche les logs en cas d'échec. Le proxy est arrêté automatiquement.

## Cas et verdicts

Les cinq cas évaluent toujours les deux côtés du contrat : la **réponse observable par le client** puis l'**état final du dépôt upstream dans Docker**.

1. `01-visibility-alice.sh` : vue d'Alice, chemins visibles, chemins absents du checkout et de l'historique, amont inchangé. *(Vert sur `server/`)*
2. `02-visibility-roles-and-auth.sh` : vues de Bob, Claire, Carole et Étienne, rejets `anon` et identifiant invalide, amont inchangé. *(Vert sur `server/`)*
3. `03-write-allowed.sh` : push autorisé de Bob (2 commits séparés `users/bob/notes.md` et `dev/stack.md`), historique linéaire, arbres confidentiels inchangés. *(Rouge sur `server/` tant que le push n'est pas implémenté)*
4. `04-write-denied.sh` : quatre pushs refusés (read-only, hors vue, collision dossier caché, branche `refs/heads/hack`), sans fuite de noms sensibles, amont inchangé. *(Vert sur `server/`)*
5. `05-concurrency-parallel-push.sh` : pushs parallèles Alice + Bob, réconciliation par `pull --rebase`, vérification des deux fichiers et de l'historique linéaire amont. *(Rouge sur `server/` tant que le push n'est pas implémenté)*

Le tableau de `run.sh test` sépare le verdict de réponse client du verdict d'état final du dépôt amont.

## Écart de format connu

`etdej/git-acl-demo` est au format `.permissions` v2 avec `files:`, `push_mode:`, `owners:` et `.org/groups/all.yaml` (supporté par `server/crates/acl` et `web/`). La spécification MVP Phase 1 D4/D5/D8 (`openspec/`) impose un sous-ensemble plus strict ; cet écart est conservé explicitement documenté.
