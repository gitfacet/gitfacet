# ADR-004 — Image Docker privée, déploiement Railway, banc E2E séparé

**Statut :** acceptée, 9 décembre 2026. Remplace l'hypothèse « un conteneur sans serveur sur Cloud Run ou Fly » de [`docs/archive/architecture.md`](../archive/architecture.md). Point 2 remplacé pour l'image open source par [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md) ; projet Railway et chaîne de la démo précisés par [ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md).

## Contexte

La passerelle doit tourner à côté de josh-proxy durci, devant le dépôt GitHub de l'entreprise, avec une vraie connexion d'entreprise (OIDC). Le banc E2E, lui, doit rester hermétique : pas d'OIDC réel, pas de GitHub, pas de secret. Le projet est privé : aucune image ne doit être publiée publiquement.

## Décision

1. **Une image générique, assemblée depuis `dist/Dockerfile` via `dist/assemble.sh`** : passerelle compilée en mode release et josh-proxy épinglé et durci (`uploadpack.allow*SHA1InWant=false`). La même image sert partout ; seule la configuration change.
2. **Image privée uniquement (aucun registre public).** Le workflow CD prépare un dossier distribuable autonome (`dist/release/`, contenant uniquement le code source isolé `server/` et les fichiers Docker/Railway, simulant le futur dépôt de publication privé) puis Railway construit directement cette image privée.
3. **Railway pour le déploiement réel** : `IDENTITY_PROVIDER=oidc` avec l'application OIDC réelle (`OIDC_ISSUER`, `OIDC_AUDIENCES`, `OIDC_CLI_CLIENT_ID`… et `ORG_DOMAIN` selon le fournisseur), devant le vrai dépôt GitHub (`GITACL_REPO`, `GITACL_UPSTREAM_TOKEN`). Les secrets sont des variables de l'hôte, jamais dans le dépôt. Le déploiement attend que `/ready` réponde 200.
4. **Banc E2E séparé** : `IDENTITY_PROVIDER=dev` devant un dépôt Git local en conteneur, construit depuis `tests/e2e/passerelle.Dockerfile` ; aucun secret, aucun accès à Railway ni à GitHub.
5. **Chaîne CI/CD en 3 étapes** (`.github/workflows/`) :
   - **`ci.yml`** : vérifie les tests Rust (`server/`, `cli/`), les bancs E2E (`phase0`, `idp`, `e2e-core`), l'assemblage `dist/assemble.sh` et la construction + smoke test Docker sur chaque PR et push sur `main`, sans publication ;
   - **`cd-dist.yml`** : après réussite de `ci` sur `main`, assemble et publie le dossier autonome `dist/release/` (et l'artefact `dist-release`) après validation du build Docker ;
   - **`cd-railway.yml`** : après réussite de `cd-dist` sur `main`, déploie uniquement `dist/release/` sur Railway (`railway up --ci --path-as-root ... dist/release`).

## Conséquences

- Une instance Railway ne doit jamais tourner en `dev` : la passerelle refuse déjà de démarrer en `dev` si une variable `OIDC_*` ou `ORG_DOMAIN` est présente ([ADR-005](ADR-005-authentification-duale.md)).
- Le contenu de `dist/` et de `.github/` est maintenu à part de la documentation ; leur comportement attendu est dans [`image-deployable`](../../openspec/specs/image-deployable/spec.md) et [`banc-e2e`](../../openspec/specs/banc-e2e/spec.md).

## Alternatives écartées

- **Image publique** (Docker Hub, registre GitHub public) : exposerait un projet privé.
- **Banc E2E sur l'instance Railway** : dépendrait du réseau et de secrets, non reproductible.
- **Cloud Run ou Fly sans disque** : démarrage à froid coûteux pour josh (cache des dépôts), non mesuré hors poste local.
