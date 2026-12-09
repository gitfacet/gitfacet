# git-acl / GitFacet

**Un seul dépôt Git d'entreprise, et chacun ne voit que les dossiers auxquels il a droit.** git-acl est une passerelle placée devant le dépôt GitHub de l'entreprise : chaque personne clone, tire et poussera avec le vrai `git`, mais reçoit une version filtrée du dépôt (fichiers, historique et messages de commit compris), calculée à partir de fichiers de droits rangés dans le dépôt lui-même.

## Le problème

Git lie chaque commit à l'arbre complet du dépôt : on ne peut pas cacher un dossier à quelqu'un sans lui cacher tout le dépôt. Les solutions habituelles (multiplier les dépôts, `sparse-checkout`, `git filter-repo`) laissent fuir l'historique ou cassent l'arborescence unique. Notion ou Google Drive savent partager par dossier, mais sans commits atomiques, sans vrais diffs ni fusions.

## Comment ça marche

```text
git (alice) ──HTTPS──▶ passerelle git-acl ──adresse épinglée @H + filtre──▶ josh-proxy durci ──▶ dépôt amont (GitHub)
                         │
                         ├─ identité : qui est-ce ? (dev ou OIDC)
                         ├─ droits   : .org/ et **/.permissions lus au commit H
                         └─ vue      : filtre josh propre à alice, historique coupé à ses octrois
```

1. **Les droits vivent dans le dépôt.** `.org/admins.yaml` (super-admins), `.org/groups/<nom>.yaml` (groupes) et un `.permissions` par dossier (`read`, `write`, `admin` ; `inherit: false` pour fermer un dossier). `@all` désigne toute personne connectée. Format : [`format-permissions`](openspec/specs/format-permissions/spec.md).
2. **Une vue par personne.** [josh-proxy](https://github.com/josh-project/josh) calcule une chaîne de commits Git valides qui ne contient que ce que la personne peut lire. La passerelle lit la tête `H` et les règles à ce même commit, puis sert la vue épinglée sur `H` : un commit qui ferme un dossier n'est jamais servi avec les anciennes règles.
3. **Historique coupé dans le temps.** Un dossier partagé à une date n'apparaît qu'à partir de cette date ; un dossier retiré disparaît aussi de l'historique.
4. **Une seule branche, `main`.** Pas d'autre branche ni d'étiquette servie.
5. **Push contrôlé** (spécifié, pas encore construit : tout push répond 403 aujourd'hui). Chaque refus s'écrit `remote: git-acl: refusé : <chemin> : <code> : <explication>`, sans jamais révéler un chemin caché.

## Structure du dépôt

| Dossier | Contenu |
|---|---|
| [`server/`](server/README.md) | Passerelle Rust : `crates/acl` (droits, pur) et `crates/gateway` (binaire `git-acl-gateway`) |
| [`cli/`](cli/README.md) | CLI `gfct` : connexion et assistant d'identifiants de `git` |
| `dist/` | Image Docker privée de production (cible Railway) |
| [`tests/`](tests/README.md) | Bancs : Phase 0 (josh seul), fournisseur d'identité simulé, E2E de bout en bout |
| [`openspec/`](openspec/specs/README.md) | Spécifications canoniques (`openspec/specs/`) et propositions de changement (`openspec/changes/`) |
| [`docs/`](docs/README.md) | Décisions (ADR), architecture, archive |
| [`examples/company-repo/`](examples/company-repo/) | Dépôt d'exemple, lu par les tests de `server/crates/acl` |
| [`site/`](site/index.html), [`web/`](web/) | Page de présentation statique et interface web Next.js (avenir décidé dans le ticket #11) |

## Se connecter avec `gfct`

```bash
cargo install --path cli
gfct auth login --url https://git.acme.test
git clone https://git.acme.test/acme/company-brain.git
```

`gfct` lit l'adresse de connexion annoncée par la passerelle (`/.well-known/oauth-protected-resource`, norme RFC 9728), ouvre la connexion d'entreprise dans le navigateur, garde le jeton sur le poste (`~/.config/gitfacet/hosts.json`, lisible par son seul propriétaire) et configure `git` pour l'utiliser sur cette seule adresse. Détails : [`cli/README.md`](cli/README.md), spécification [`cli`](openspec/specs/cli/spec.md).

## Lancer en local

josh-proxy doit être **durci** (trois réglages `uploadpack.allow*SHA1InWant` à `false`) ; la passerelle refuse de démarrer sinon. Commandes complètes : [`server/README.md`](server/README.md).

```bash
IDENTITY_PROVIDER=dev GITACL_REPO=etdej/git-acl-demo cargo run -p git-acl-gateway
git clone http://claire:claire@127.0.0.1:8080/etdej/git-acl-demo.git
```

En `IDENTITY_PROVIDER=dev`, l'identité est le nom d'utilisateur de l'adresse, **sans aucune vérification** : réservé au développement local et au banc E2E, jamais exposé.

## Tests de bout en bout

```bash
tests/run.sh          # tous les bancs
tests/e2e/run.sh      # banc E2E seul
```

Le banc E2E est **hermétique** : passerelle compilée depuis `server/`, josh-proxy durci et dépôt Git amont local, tous en conteneurs, identité `dev`, aucun accès à GitHub ni à un fournisseur d'identité réel. Chaque scénario est vérifié côté client et côté dépôt amont. Catalogue des 72 scénarios : [`tests/e2e/SCENARIOS.md`](tests/e2e/SCENARIOS.md) ; spécification : [`banc-e2e`](openspec/specs/banc-e2e/spec.md).

## Déploiement sur Railway

La production tourne sur Railway avec une **image Docker privée** construite depuis `dist/Dockerfile` (passerelle + josh-proxy durci), jamais publiée dans un registre public. Configuration : `IDENTITY_PROVIDER=oidc`, `OIDC_ISSUER`, `OIDC_AUDIENCES`, `ORG_DOMAIN`, `OIDC_CLI_CLIENT_ID`, `PUBLIC_URL`, `GITACL_REPO` et `GITACL_UPSTREAM_TOKEN` (jeton de service GitHub), tous en variables de Railway. Le trafic bascule quand `/ready` répond 200. Décision : [ADR-004](docs/adr/ADR-004-packaging-docker-railway.md) ; spécification : [`image-deployable`](openspec/specs/image-deployable/spec.md).

## Documentation

- [`docs/README.md`](docs/README.md) : index et état d'avancement.
- [`openspec/specs/`](openspec/specs/README.md) : comportement attendu, source de vérité.
- [`docs/adr/`](docs/adr/README.md) : décisions et leurs raisons.
- [`docs/architecture-modules.md`](docs/architecture-modules.md) : architecture du code et modules injectables.
- [`etdej/git-acl-demo`](https://github.com/etdej/git-acl-demo) : dépôt de démonstration (entreprise fictive Acme).
- [Tickets GitHub](https://github.com/eltonio450/git-acl/issues) : suivi des travaux.
