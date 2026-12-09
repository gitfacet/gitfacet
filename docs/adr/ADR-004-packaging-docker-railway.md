# ADR-004 — Image Docker privée, déploiement Railway, banc E2E séparé

**Statut :** acceptée, 9 décembre 2026. Remplace l'hypothèse « un conteneur sans serveur sur Cloud Run ou Fly » de [`docs/archive/architecture.md`](../archive/architecture.md).

## Contexte

La passerelle doit tourner à côté de josh-proxy durci, devant le dépôt GitHub de l'entreprise, avec une vraie connexion d'entreprise (OIDC). Le banc E2E, lui, doit rester hermétique : pas d'OIDC réel, pas de GitHub, pas de secret. Le projet est privé : aucune image ne doit être publiée publiquement.

## Décision

1. **Une image générique, construite depuis `dist/Dockerfile`** : passerelle compilée en mode release et josh-proxy épinglé et durci (`uploadpack.allow*SHA1InWant=false`). La même image sert partout ; seule la configuration change.
2. **Image privée uniquement.** Elle est publiée dans un registre privé (ou construite directement par Railway depuis le dépôt privé), jamais dans un registre public.
3. **Railway pour le déploiement réel** : `IDENTITY_PROVIDER=oidc` avec l'application OIDC réelle (`OIDC_ISSUER`, `OIDC_AUDIENCES`, `ORG_DOMAIN`, `OIDC_CLI_CLIENT_ID`…), devant le vrai dépôt GitHub (`GITACL_REPO`, `GITACL_UPSTREAM_TOKEN`). Les secrets sont des variables de l'hôte, jamais dans le dépôt. Le déploiement attend que `/ready` réponde 200.
4. **Banc E2E séparé** : `IDENTITY_PROVIDER=dev` devant un dépôt Git local en conteneur, construit depuis `tests/e2e/passerelle.Dockerfile` ; aucun secret, aucun accès à Railway ni à GitHub.
5. **Intégration continue** (`.github/workflows/`) : le banc E2E à chaque demande de fusion ; la construction de l'image privée et le déploiement Railway seulement depuis `main`.

## Conséquences

- Une instance Railway ne doit jamais tourner en `dev` : la passerelle refuse déjà de démarrer en `dev` si une variable `OIDC_*` ou `ORG_DOMAIN` est présente ([ADR-005](ADR-005-authentification-duale.md)).
- Le contenu de `dist/` et de `.github/` est maintenu à part de la documentation ; leur comportement attendu est dans [`image-deployable`](../../openspec/specs/image-deployable/spec.md) et [`banc-e2e`](../../openspec/specs/banc-e2e/spec.md).

## Alternatives écartées

- **Image publique** (Docker Hub, registre GitHub public) : exposerait un projet privé.
- **Banc E2E sur l'instance Railway** : dépendrait du réseau et de secrets, non reproductible.
- **Cloud Run ou Fly sans disque** : démarrage à froid coûteux pour josh (cache des dépôts), non mesuré hors poste local.
