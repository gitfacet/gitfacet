# web/ — plan de contrôle GitFacet

Application Next.js qui relie une **organisation Clerk** à des **dépôts GitHub** par la GitHub App publique `GitFacet`, et fournit à la passerelle SaaS le jeton d'accès limité à un dépôt.

## Ce que fait l'application

1. **Workspace dashboard** (`/<workspace>`): dépôts de l'organisation Clerk active, regroupés par installation GitHub. Un administrateur connecte des dépôts, synchronise, active ou désactive un dépôt, détache une installation. Un membre voit la liste et les commandes.
2. **Replica page** (`/<workspace>/gh/<owner>/<repo>`, named `<workspace>/gh/<owner>/<repo>`; the old `/repos/<owner>/<repo>` redirects there). Signed-out visitors to `/` land on the public home page `/home`; signed-in users go to their workspace at `/<workspace>`. The page shows the two commands to copy (`gfct auth login --url …`, then `git clone …`) and the permissions explorer. The clone URL names the replica too: `<gateway>/<workspace>/gh/<owner>/<repo>.git`; the gateway still accepts the older `<gateway>/<owner>/<repo>.git`.
3. **Internal API** (`POST /api/internal/repo-token`): the gateway asks "can this user read this repository, and with which token?". It sends `workspace` (the slug from the clone URL) when the URL names one, and the lookup is then limited to that workspace. Réponse à coût constant, même refus pour tous les cas négatifs.
4. **Santé** (`GET /api/health`) : 200 si Postgres répond, sinon 503.

## Commandes

| Commande | Rôle |
|---|---|
| `npm test` | tests unitaires et d'interface, sans réseau (Clerk, GitHub, Postgres simulés) |
| `npm run typecheck` | vérification des types |
| `npm run migrate` | applique les migrations Postgres (`DATABASE_URL` requise) |
| `bash scripts/ci.sh` | chaîne complète de la CI : installation, tests, types, construction |
| `bash scripts/test-migrations.sh` | migrations sur un Postgres jetable dans Docker |
| `docker build -t gitfacet-web --build-arg NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY=pk_… .` | image de production |

## Variables d'environnement

| Variable | Obligatoire | Rôle |
|---|---|---|
| `DATABASE_URL` | oui | Postgres. Adresse privée Railway : rien à ajouter ; adresse publique : `?sslmode=require` |
| `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` | oui, **à la construction** | clé publique Clerk, figée dans le code du navigateur et dans la politique de contenu |
| `CLERK_SECRET_KEY` | oui | clé secrète Clerk |
| `NEXT_PUBLIC_CLERK_SIGN_IN_URL`, `NEXT_PUBLIC_CLERK_SIGN_UP_URL` | non | `/sign-in`, `/sign-up` |
| `INTERNAL_API_SECRET` | oui | secret partagé avec la passerelle, 32 caractères au moins. Plus court : la route interne répond toujours 401 |
| `INTERNAL_API_SECRET_PREVIOUS` | non | ancien secret, accepté pendant une rotation |
| `APP_URL` | oui | origine publique de `web` (`https://gitfacet.com`) ; toute modification doit venir de cette origine |
| `GITACL_PUBLIC_URL` | oui | origine publique de la passerelle (`https://git.gitfacet.com`), utilisée dans les commandes affichées |
| `GITHUB_APP_ID`, `GITHUB_APP_SLUG` | oui | identifiant et nom court de la GitHub App |
| `GITHUB_APP_CLIENT_ID`, `GITHUB_APP_CLIENT_SECRET` | oui | échange du code OAuth au retour d'installation |
| `GITHUB_APP_PRIVATE_KEY` | oui | clé privée de l'application : PEM, PEM sur une ligne avec des `\n`, ou base64 du PEM |
| `GITHUB_WEBHOOK_SECRET` | oui | signature des webhooks (sans elle : 503) |
| `GITHUB_STATE_SECRET` | oui | signature du `state` d'installation et du cookie de choix, 32 octets au moins |
| `GITHUB_API_URL`, `GITHUB_WEB_URL` | non | défauts `https://api.github.com`, `https://github.com` |
| `GITFACET_MIGRATE_ON_START` | non | `1` par défaut ; `0` saute les migrations au démarrage du conteneur |

Une variable obligatoire absente arrête la route concernée avec 503 et une ligne d'erreur qui nomme la variable, jamais sa valeur.

## Réglages de la GitHub App

Deux applications : `GitFacet` (production, `https://gitfacet.com`) et `GitFacet Staging` (préproduction, `https://staging.gitfacet.com`), car une application n'a qu'une adresse de webhook.

| Réglage | Valeur |
|---|---|
| Visibilité | publique |
| Permissions de dépôt | `Contents` : lecture et écriture ; `Metadata` : lecture |
| Événements | `Installation target`, `Repository` (`installation` et `installation_repositories` sont toujours envoyés) |
| « Request user authorization (OAuth) during installation » | activé |
| Callback URL | `https://gitfacet.com/api/github/callback` |
| Webhook URL | `https://gitfacet.com/api/github/webhook`, avec le secret `GITHUB_WEBHOOK_SECRET` |
| Expiration des jetons utilisateur | activée |

Le manifeste de référence est `infra/github-app/manifest.json`.

## Réglages Clerk

- Organisations activées ; le rôle `org:admin` connecte des dépôts, tout membre les voit.
- Le jeton d'identité utilisé par `gfct` porte `sub = user_…` : c'est l'identifiant que la passerelle envoie dans `user_id`.
- Domaine personnalisé de l'API frontale (production) : construire l'image avec la clé publique de production pour que la politique de contenu l'autorise.

## Sécurité

- Toutes les pages et routes passent par Clerk et exigent une session, sauf connexion et inscription. Exclues de Clerk, chacune avec sa propre authentification : `/api/internal/*` (secret partagé), `/api/github/webhook` (signature), `/api/health` (public).
- En-têtes sur toutes les réponses : `Strict-Transport-Security`, politique de contenu compatible Clerk, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Permissions-Policy`.
- Installation : `state` signé (HMAC) lié à l'utilisateur et à un cookie, preuve que l'installation figure parmi celles de l'utilisateur sur GitHub, preuve d'administration du compte GitHub, rôle Clerk revérifié. Un webhook ne rattache jamais rien.
- Jetons d'installation : limités à un seul dépôt, gardés en mémoire vive (50 minutes au plus), jamais en base, sur disque ni au journal.

## Points à vérifier sur la vraie GitHub App (plan §6)

| N° | Fait supposé | Si faux |
|---|---|---|
| V1 | `GET /user/memberships/orgs/<login>` répond avec le jeton utilisateur de l'application | ajouter la permission d'organisation `Members : lecture`, sans changer le code |
| V2 | Avec l'autorisation pendant l'installation, GitHub renvoie `code`, `state` et `installation_id` | le rattachement par choix (`/connect/choose`) couvre le cas |
| V3 | L'entrée publique de Railway ajoute `X-Forwarded-For`, le réseau privé jamais | sans objet ici : Next.js ajoute lui-même cet en-tête à chaque requête, la vérification n'est donc pas faite ; le secret partagé est le contrôle |
