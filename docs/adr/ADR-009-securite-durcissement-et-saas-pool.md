# ADR-009 — Sécurité : durcissement issu de l'audit et pool de josh du SaaS

**Statut :** acceptée, 10 décembre 2026. Mise en œuvre par les PR #29, #31, #32 (durcissement) et #45 (`JoshPool`, image `gitfacet-saas`). Les arbitrages restants après l'audit sont suivis dans l'issue #26.

## Contexte

L'audit de sécurité du 9 décembre 2026 (commit `e22268e`) a relevé **28 constats**, `SEC-01` à `SEC-28` : 2 critiques, 8 hauts, 14 moyens, 4 bas ([`audit-findings.md`](../security/audit-findings.md)). Les deux critiques permettaient de prendre la production par une demande de fusion venant d'une copie du dépôt (`SEC-01`) et de se faire passer pour n'importe qui (`SEC-02`). Le SaaS ajoute un risque propre : plusieurs organisations clientes sur une même passerelle, avec un processus josh par organisation ([`threat-model.md`](../security/threat-model.md) §4.2).

Cette fiche consigne les décisions de fond ; le détail des corrections est dans [`remediation-plan.md`](../security/remediation-plan.md).

## Décision

### Chaîne de livraison

1. **`SEC-01` — séparation lecture/écriture et gardes `workflow_run`.** `cd-dist` est coupé en deux travaux : `package` (lecture seule, exécute `dist/assemble.sh`, publie l'artefact) et `publish` (écriture, ne fait que télécharger l'artefact et commiter, n'exécute aucun script du dépôt). Tout workflow lancé par `workflow_run` (déclenchement à la fin d'un autre workflow) vérifie que l'exécution d'origine vient d'un push sur `main` **de ce dépôt** (`head_repository.full_name == github.repository`) : une demande de fusion venant d'une copie du dépôt ne peut plus rien déclencher de privilégié. `persist-credentials: false` sur chaque `actions/checkout` (le jeton n'est pas laissé dans la configuration `git`).
2. **`SEC-06` — tout est épinglé.** Chaque action GitHub est désignée par l'empreinte complète de son commit (40 caractères), la CLI Railway est un binaire officiel vérifié par empreinte ; Dependabot propose les mises à jour.
3. **`SEC-23` — déploiement dans un environnement GitHub protégé** (`production`, branche `main` seulement).

### Identité

4. **`SEC-02` — OIDC fermé par défaut.** Sans `ORG_DOMAIN` (domaine d'adresse autorisé) ni `OIDC_ORG_ID` (organisation Clerk autorisée), la passerelle refuse de démarrer en mode `oidc`. Seule exception lue dans l'environnement : `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1`, réservée aux bancs. En SaaS, le binaire pose par programme `allow_multi_org: true` (jamais lu dans l'environnement) : la vérification d'appartenance est déléguée à `web`, qui la refait à chaque demande de jeton.
5. **`SEC-08` — jetons d'une heure.** La durée de vie maximale acceptée d'un jeton d'identité passe de 24 h à 1 h par défaut (`OIDC_MAX_LIFETIME_SECS`), conformément à [ADR-005](ADR-005-authentification-duale.md). La démo et les bancs peuvent poser explicitement 86 400 s tant que les jetons Clerk de test durent 24 h. Le champ `nbf` (« pas valable avant ») est contrôlé (`SEC-22`).
6. **`SEC-27` — CLI `gfct` durcie.** Dossier de configuration en `0700`, fichiers en `0600`, ouverture sans suivre les liens symboliques (`O_NOFOLLOW`), verrou de fichier (`flock`) pendant un renouvellement, PKCE S256 (protection contre le vol du code de connexion), contrôle de `iss` et `exp`, HTTPS imposé, confirmation de l'émetteur à la première connexion vers un nouvel hôte quand le terminal est interactif.

### Passerelle

7. **`SEC-03` — un push ne peut pas greffer un objet caché.** Le contrôle se fait dans un premier dépôt temporaire (`Work`) qui ne contient que la vue de la personne et les objets poussés ; l'amont non filtré n'est récupéré que dans un **second** dépôt, qui emprunte les objets du premier. `git index-pack --strict` vérifie les objets poussés ; tout objet référencé par le nouveau commit doit être présent dans le premier dépôt (`rev-list --objects --missing=print`), et chaque objet à rejouer y est revérifié avant le rejeu : un arbre qui pointe vers un fichier caché absent du paquet est refusé. Prouvé par `T-PUSH-01/02`, rouges avant correctif, verts après.
8. **`SEC-04`, `SEC-05`, `SEC-12` — disponibilité.** Corps de push lu en flux et décompressé avec un plafond (gzip borné), droits calculés avant la lecture du corps, taille maximale par défaut 256 Mio, nombre de pushs simultanés et de connexions borné, limite de pushs par minute, délais sur chaque appel réseau et chaque `git`, `/ready` mis en cache 5 s en cas de succès.
9. **`SEC-21`, `SEC-25` — `git` isolé.** Toutes les commandes `git` passent par une seule fonction (`git_command`, dans `server/crates/core/src/gitcmd.rs`) : environnement vidé, redirections et protocoles `file`/`ext` interdits, jeton jamais en argument ni dans les journaux ou messages d'erreur, adresses jamais recopiées avec leurs identifiants.

### Plan de contrôle `web` et GitHub App

10. **`SEC-07` — route interne protégée.** `POST /api/internal/repo-token` compare l'empreinte SHA-256 du secret reçu à celle du secret attendu, en temps constant (`timingSafeEqual`) ; un secret de moins de 32 caractères désactive la route ; un second secret (`INTERNAL_API_SECRET_PREVIOUS`) permet la rotation sans coupure. Dépôt inconnu, désactivé ou personne non membre donnent la même réponse, au même coût.
11. **`SEC-09` — pas de détournement d'installation.** Lier une installation de la GitHub App exige deux preuves : administrateur de l'organisation Clerk **et** propriétaire ou administrateur du compte GitHub, vérifié par `GET /user/installations` avec le jeton de l'utilisateur. Jamais de liaison à partir d'un seul paramètre d'adresse ni d'un webhook. Pour obtenir ce jeton à l'installation, le manifeste de l'App pose `request_oauth_on_install: true` et s'abonne à `repository` (arbitrage de [`wave2-reconciliation.md`](../design/wave2-reconciliation.md), qui remplace les choix C7 et §8 du plan d'infrastructure). Les jetons d'installation sont limités à **un seul dépôt**, valables 1 h au plus, gardés en mémoire seulement.
12. **`SEC-10` — isolation entre locataires.** Toute clé de cache commence par l'espace de travail ; un processus josh et un dossier de cache par espace de travail.

### Portes CI bloquantes

13. Chaque demande de fusion et chaque push sur `main` passent, sans `continue-on-error` : `trivy` (configuration Docker et `infra/`, image, secrets dans les couches), `zizmor` et `actionlint` (analyse des workflows), `cargo-audit` et `cargo-deny` (failles, licences, sources des dépendances Rust), `npm audit`, inventaire des composants au format CycloneDX (SBOM), et le banc d'attaque `tests/e2e/run-security.sh` (75 scénarios). Toute exception est datée, justifiée et limitée à un chemin.

### Pool de josh du SaaS (`JoshPool`, issue #15)

14. **Rotation des ports sur 64 emplacements.** josh-proxy n'active pas la réutilisation d'adresse (`SO_REUSEADDR`) : un port libéré reste inutilisable environ une minute. Chaque lancement prend le port libre suivant d'une plage de 64 à partir de `JOSH_POOL_BASE_PORT`.
15. **`--require-auth` sur chaque josh.** Sans lui, josh relaie une requête anonyme vers l'amont avec ses propres identifiants. L'option atténue le point O4 (ports de josh joignables par les autres services du projet Railway) sans le supprimer.
16. **Aucun processus en root.** L'image `joshproject/josh-proxy` n'a pas d'outil pour changer d'utilisateur (point V4) : l'image SaaS installe `su-exec`. Le conteneur démarre en root le temps de donner le volume `/cache/josh` à l'utilisateur `git` (UID 2001), puis se remplace par `su-exec 2001:2001 tini -- gitfacet-saas`. `tini`, processus n° 1 sans droits, ramasse les `git` orphelins. La règle `trivy` `DS-0002` (« l'image ne déclare pas d'utilisateur non root ») est ignorée **uniquement** pour `dist/Dockerfile.saas`, avec justification et date de revue, dans [`.trivyignore.yaml`](../../.trivyignore.yaml).

## Conséquences

- Les valeurs par défaut plus strictes (domaine ou organisation obligatoire, jeton d'1 h, `PUBLIC_URL` obligatoire, 256 Mio) obligent à régler les variables Railway avant chaque déploiement : la démo les reçoit d'OpenTofu ([ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md)).
- Un client anonyme reçoit `401` (et non plus `404`) sur un dépôt non servi ([ADR-007](ADR-007-pipeline-multi-locataire.md)).
- Le délai de révocation d'un membre en SaaS est de 60 s au plus (cache d'appartenance de la passerelle).
- Risques acceptés pour la version 1 : ports de josh joignables par le réseau privé Railway (O4, atténué par `--require-auth`) ; une seule instance de `gateway` (volume non partageable).
- Reste à arbitrer dans l'issue #26 (choix par défaut sûrs déjà en place) : format des identités en SaaS (O1, [ADR-006](ADR-006-revue-pr1.md) point 5), requête interne signée ou émission des jetons dans la passerelle (`SEC-07`, cible), lien entre auteur des commits et identité (`SEC-26`), qui peut connecter des dépôts (O2), image minimale (`SEC-18`).

## Alternatives écartées

- **Corriger `cd-dist` en gardant un seul travail avec droit d'écriture** : le script du dépôt tournerait toujours à côté du jeton d'écriture.
- **Accepter tout email vérifié par l'émetteur** : n'importe quel compte du même émetteur devient `etienne` (`SEC-02`).
- **Garder le port fixe par emplacement** : `Busy` pendant une minute après chaque reprise d'emplacement.
- **Exception `trivy` globale sur `DS-0002`** : masquerait une régression de l'image OSS, qui tourne déjà sans root.
- **Ne pas vérifier les deux droits à la liaison de l'App GitHub** : un simple administrateur d'un dépôt capterait les dépôts ajoutés plus tard à l'installation.

## Références

- [`threat-model.md`](../security/threat-model.md), [`audit-findings.md`](../security/audit-findings.md), [`remediation-plan.md`](../security/remediation-plan.md)
- [`saas-multitenant-blueprint.md`](../design/saas-multitenant-blueprint.md) §3.1–3.2 et §4.3–4.5, [`wave2-reconciliation.md`](../design/wave2-reconciliation.md)
- Écarts de mise en œuvre : [`saas-josh-pool/design.md`](../../openspec/changes/saas-josh-pool/design.md), [`saas-web-github-app/design.md`](../../openspec/changes/saas-web-github-app/design.md), [`passe2-coeur-modulaire/design.md`](../../openspec/changes/passe2-coeur-modulaire/design.md)
- [`ci.yml`](../../.github/workflows/ci.yml), [`cd-dist.yml`](../../.github/workflows/cd-dist.yml), [`dist/Dockerfile.saas`](../../dist/Dockerfile.saas)
- Issues #15, #26
