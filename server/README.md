# git-acl — serveur (Rust)

Passerelle Git Smart HTTP devant [`josh-proxy`](https://josh-project.dev). Pour chaque requête de fetch ou de push, elle identifie l'utilisateur, lit la tête H de la branche servie, compile ses droits **au commit H** (`.permissions` + `.org/`) en filtre Josh, puis relaie la requête vers `josh-proxy` à l'adresse épinglée sur ce même H. Plan et limites : [`docs/plan-passerelle-fetch.md`](../docs/plan-passerelle-fetch.md).

```text
git client ──► git-acl-gateway ──(URL @H + filtre)──► josh-proxy durci (127.0.0.1) ──► GitHub
```

| Crate | Rôle |
|---|---|
| `crates/acl` | Parsing strict, résolution des rôles, `Acl::compile(user)` → filtre Josh, règles de push (`push_policy`), droits dans le temps (`periods`). Pur, sans I/O. |
| `crates/gateway` | Binaire `git-acl-gateway` : auth, tête et règles lues par Josh (mémoire rangée par commit), proxy HTTP, réécriture de l'annonce des références, push contrôlé (`push.rs`). |

## Lancer en local

josh-proxy **doit être durci** : sans ces trois réglages Git à `false`, il sert n'importe quel objet caché à qui connaît son identifiant. La passerelle le vérifie au démarrage et refuse de démarrer (code 2) devant un josh non durci.

```bash
GIT_CONFIG_COUNT=3 \
GIT_CONFIG_KEY_0=uploadpack.allowAnySHA1InWant      GIT_CONFIG_VALUE_0=false \
GIT_CONFIG_KEY_1=uploadpack.allowReachableSHA1InWant GIT_CONFIG_VALUE_1=false \
GIT_CONFIG_KEY_2=uploadpack.allowTipSHA1InWant       GIT_CONFIG_VALUE_2=false \
  josh-proxy --remote=https://github.com --local=/tmp/josh-cache --port 8000
```

Ou avec l'image officielle (même version que le banc `tests/e2e/`) :

```bash
docker run --rm -p 127.0.0.1:8000:8000 \
  -e JOSH_REMOTE=https://github.com -e JOSH_HTTP_PORT=8000 \
  -e GIT_CONFIG_COUNT=3 \
  -e GIT_CONFIG_KEY_0=uploadpack.allowAnySHA1InWant      -e GIT_CONFIG_VALUE_0=false \
  -e GIT_CONFIG_KEY_1=uploadpack.allowReachableSHA1InWant -e GIT_CONFIG_VALUE_1=false \
  -e GIT_CONFIG_KEY_2=uploadpack.allowTipSHA1InWant       -e GIT_CONFIG_VALUE_2=false \
  joshproject/josh-proxy:r26.08.28
```

```bash
IDENTITY_PROVIDER=dev GITACL_REPO=etdej/git-acl-demo cargo run -p git-acl-gateway
```

```bash
git clone http://claire:x@127.0.0.1:8080/etdej/git-acl-demo.git
```

Avec Clerk (OIDC) : voir « Identité » plus bas ; le jeton s'obtient sur la page `/git-token` du front `web/` et se colle comme mot de passe.

## Configuration

| Variable | Défaut | Rôle |
|---|---|---|
| `GITACL_REPO` | `GITHUB_REPO` | Dépôt chez l'upstream de Josh, ex. `etdej/git-acl-demo`. Seul ce chemin est servi. `GITHUB_REPO` est accepté en repli, aussi sous forme d'URL (`https://github.com/o/r.git`, `git@github.com:o/r.git`). L'un des deux est obligatoire. |
| `GITACL_JOSH_URL` | `http://127.0.0.1:8000` | josh-proxy durci. **Ne doit être joignable que par la passerelle.** |
| `GITACL_LISTEN` | `0.0.0.0:$PORT`, sinon `0.0.0.0:8080` | Adresse d'écoute (`PORT` est fourni par Railway). |
| `GITACL_BRANCH` | `main` | Seule branche servie ; elle porte les règles. |
| `GITACL_STATE_DIR` | `$TMPDIR/git-acl` | Dossier d'état privé (règles, dépôts de push). Créé ou ramené en 0700 ; refusé s'il est un lien symbolique ou appartient à un autre compte. |
| `GITACL_UPSTREAM_TOKEN` / `GITACL_UPSTREAM_USER` | `GITHUB_TOKEN` / `x-access-token` | Identifiants envoyés à Josh pour un upstream privé (lecture et écriture). Jamais dans la ligne de commande des processus `git` : passés par l'environnement. |
| `GITACL_MAX_FILE_BYTES` | `104857600` (100 Mio) | Taille maximale d'un fichier poussé (`fichier-trop-gros`). |
| `GITACL_MAX_PUSH_BYTES` | `268435456` (256 Mio) | Taille maximale d'une requête de push, comptée pendant la lecture (`413` dès le dépassement). Sans droit d'écriture, le corps est refusé au-delà de 4 Mio. |
| `GITACL_MAX_CONCURRENT_PUSHES` | `2` | Pushs traités en même temps ; au-delà, `503` avec `Retry-After: 5`. |
| `GITACL_MAX_CONNECTIONS` | `256` | Requêtes en cours en même temps. |
| `GITACL_PUSHES_PER_MINUTE` | `6` | Pushs par identité et par minute ; au-delà, push refusé (code `debit`). Inactif en `dev`. |
| `GITACL_GIT_TIMEOUT_SECS` | `120` | Durée maximale d'une commande `git` lancée par la passerelle (arrêtée au-delà). |
| `GITACL_UPSTREAM_TIMEOUT_SECS` | `60` | Inactivité maximale d'un appel à josh (lecture interrompue au-delà). |
| `GITACL_DEV_ALLOW_REMOTE` | — | `1` : autorise `IDENTITY_PROVIDER=dev` sur une adresse autre que la boucle locale (bancs en conteneur seulement). |
| `GITACL_JOSH_LOCAL_DIR` | posé par `entrypoint.sh` | Dossier de josh en mode tout-en-un : `/ready` répond `503` au-delà de 28 paquets. |
| `IDENTITY_PROVIDER` | `oidc` | `oidc` ou `dev`. Aucun repli de l'un vers l'autre. |
| `OIDC_ISSUER` | — (obligatoire en `oidc`) | Émetteur en https. Clerk : URL de la Frontend API (`https://<instance>.clerk.accounts.dev` ou `https://clerk.<domaine>`). Google : `https://accounts.google.com`. |
| `OIDC_AUDIENCES` | — | Valeurs admises pour `aud`, séparées par des virgules (ex. l'URL publique de la passerelle). `OIDC_AUDIENCES` ou `OIDC_CLI_CLIENT_ID` est obligatoire en `oidc`. |
| `ORG_DOMAIN` | — | Domaine des emails acceptés ; l'identité est la partie avant `@`. **`ORG_DOMAIN` ou `OIDC_ORG_ID` est obligatoire** (Google : `ORG_DOMAIN`). Sinon la passerelle refuse de démarrer, sauf `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1` (tout email vérifié accepté, jamais en production). |
| `OIDC_ORG_ID` | — | Clerk : n'accepter que les jetons dont `org_id` vaut cette organisation. |
| `OIDC_CLI_CLIENT_ID` | — | Client OAuth public de la CLI `gfct` (PKCE, retour sur `http://127.0.0.1:<port>/callback`), annoncé par `/.well-known/oauth-protected-resource`. Ajouté d'office aux valeurs admises pour `aud` : le jeton obtenu par la CLI porte ce client comme destinataire. |
| `OIDC_CLI_CLIENT_SECRET` | — | Seulement pour un client « application de bureau » dont le secret n'est pas confidentiel (Google). **Publié tel quel** sur la découverte. |
| `OIDC_MAX_LIFETIME_SECS` | `3600` (1 h) | Durée de vie maximale (`exp - iat`) acceptée pour un jeton d'identité, en secondes (`> 0`). |
| `PUBLIC_URL` | — (obligatoire en `oidc`) | Adresse publique de la passerelle, annoncée par la découverte de la CLI (champ `resource`). Jamais déduite de l'en-tête `Host`. |

`GITACL_ACL_TTL_SECS` n'existe plus : les règles ne vieillissent pas, elles sont lues au commit servi. Si elle est encore définie, la passerelle l'ignore et l'écrit dans son journal.

## Comportement

- **Identité `oidc` :** le mot de passe de `Authorization: Basic` est un jeton d'identité OpenID Connect (JWT RS256). La passerelle lit `{OIDC_ISSUER}/.well-known/openid-configuration` (l'émetteur annoncé doit être identique, sinon arrêt), garde en mémoire les clés de `jwks_uri` et les recharge si un `kid` inconnu arrive (au plus toutes les 30 s). Contrôles : RS256 seulement, signature, `iss`, `aud` unique et attendu, `exp` (± 60 s), `iat` pas dans le futur, `nbf` (pas encore valable), durée de vie ≤ `OIDC_MAX_LIFETIME_SECS` (`3600` s / 1 h par défaut), `email` présent et `email_verified`, `hd` = `ORG_DOMAIN` s'il est présent (obligatoire avec Google), email en `@ORG_DOMAIN` si `ORG_DOMAIN` est défini, identifiant `^[a-z0-9][a-z0-9._-]*$` sans préfixe `agent-`, `org_id` si `OIDC_ORG_ID` est défini. Jeton refusé : `401` ; émetteur injoignable : `503` sans `WWW-Authenticate`, pour que `git` n'efface pas le jeton enregistré.
- **Clerk :** un JWT template nommé `git-acl` (nom réglable côté front par `CLERK_GIT_JWT_TEMPLATE`), durée de vie 3600 s, avec les claims `{"aud": "<OIDC_AUDIENCES>", "email": "{{user.primary_email_address}}", "email_verified": "{{user.email_verified}}", "org_id": "{{org.id}}"}`. Clerk signe ce jeton en RS256 avec les clés publiées sur sa découverte OIDC.
- **Découverte CLI (RFC 9728) :** en `oidc`, `GET /.well-known/oauth-protected-resource` rend `resource`, `authorization_servers` (`[OIDC_ISSUER]`) et, si configurés, `gitfacet_cli_client_id` / `gitfacet_cli_client_secret`. `gfct auth login --url <passerelle>` s'en sert (voir [`cli/README.md`](../cli/README.md)). En `dev` : `404`.
- **Identité `dev` :** le nom d'utilisateur de `Authorization: Basic`, **sans vérification**. Toute variable `OIDC_*`/`ORG_DOMAIN` présente arrête le démarrage, de même qu'une écoute hors boucle locale sans `GITACL_DEV_ALLOW_REMOTE=1`. Jamais en production.
- **Un commit par requête.** Pour chaque requête Git, la passerelle lit une fois la tête H de `GITACL_BRANCH` (interface de requêtes de Josh, `/~/graphql`), récupère les fichiers de droits du commit H (`…/<dépôt>.git@<H>:[::**/.permissions,::.org/].git`), calcule le filtre, puis relaie vers `…/<dépôt>.git@<H><filtre>.git`. Le contenu servi et les droits appliqués viennent toujours du même commit. Les règles d'un commit ne changent jamais : elles sont gardées en mémoire par commit (256 au plus), sans durée de vie.
- **Une seule branche annoncée.** Josh annonce `HEAD` et `refs/heads/_<H>` ; la passerelle réécrit l'annonce en `HEAD` (qui pointe sur `refs/heads/<branche>`) et `refs/heads/<branche>`, rien d'autre (ni autre branche, ni étiquette). La passerelle parle toujours le protocole v0 à Josh et au client (elle ne transmet pas `Git-Protocol`) ; un client en v2, le défaut de git, se replie sur v0. Une demande en v2 (`command=…`) répond `400`.
- **Clone pendant que la branche avance.** La passerelle retient 5 minutes, par identité, à quel commit H elle a annoncé chaque identifiant de vue. La demande d'objets qui suit est servie à ce H, avec les règles de ce H : le clone réussit et reçoit la vue de H. Une demande dont l'identifiant n'a pas été annoncé à cette identité n'est servie que s'il est exactement la vue de la tête du moment pour cette identité ; sinon `403` (« objet non annoncé ») et un nouvel essai réussit.
- `info/refs?service=git-upload-pack` et `git-upload-pack` sont relayés (corps de requête `gzip` accepté). Toute URL qui contient déjà un filtre ou un commit répond `404`.
- **Push (`git-receive-pack`), contrôlé par la passerelle.** L'annonce donne la seule branche servie, à l'identifiant de la vue de l'identité au commit H. Le push est accepté ou refusé en entier : seule `refs/heads/<branche>`, sans suppression ni option de push (`branche`) ; ancien identifiant = vue à H (`avance-rapide`) ; historique linéaire (`fusion`) ; puis, commit par commit, droits d'écriture, chemins cachés, fichiers de droits, `.org/`, tailles (`GITACL_MAX_FILE_BYTES`, `GITACL_MAX_PUSH_BYTES`) et déplacements. Les commits acceptés sont rejoués par la passerelle sur l'arbre complet de H (mêmes auteur, dates et message, premier parent H) et écrits par l'adresse de Josh sans filtre épinglée sur H : l'amont n'accepte qu'une avance rapide, donc rien n'est écrit si `main` a bougé entre-temps (`amont`, « réessayez après git pull --rebase »). Un refus s'affiche côté client en lignes `remote: git-acl: refusé : <chemin> : <code> : <explication>`, puis `! [remote rejected] main -> main (refusé par git-acl)` ; le message de Josh ou de l'amont et le jeton de service restent dans le journal. Le dépôt de travail du push est privé (`GITACL_STATE_DIR/pushes/`, mode 0700) et supprimé à la fin ; `git` y tourne sans configuration globale, identifiants passés par l'environnement, jamais en argument.
- Utilisateur sans aucun droit au commit H : `403`. **Fichiers de droits invalides au commit H : `503` pour tout le monde**, sans repli sur des règles plus anciennes, avec le motif dans le journal ; le service reprend seul dès qu'un commit les corrige.
- **josh-proxy durci, vérifié.** Au démarrage, puis à chaque annonce, la passerelle refuse un Josh qui annonce `allow-tip-sha1-in-want` ou `allow-reachable-sha1-in-want` : arrêt au démarrage, `503` ensuite. Aucune demande d'objets n'est relayée avant cette vérification.
- `GET /ready` : `200` quand Josh est vérifié durci, que le fournisseur d'identité est prêt et que les règles de la tête actuelle sont valides ; `503` sinon. Un succès est gardé 5 s (tant que la tête ne change pas), un échec jamais ; une seule vérification à la fois. `GET /healthz` : `200` dès que le processus répond, sans appel à josh.
- **Limites.** Adresse (chemin + paramètres) de plus de 8 Kio : `414`. Les erreurs de josh ne sont jamais renvoyées au client (message générique) ; le journal n'en garde que le code d'état.
- **Maintenance de Josh.** josh-proxy r26.08.28 ne lit plus son dépôt interne au-delà de 32 paquets d'objets (« The slotmap turned out to be too small with 32 entries » : lectures `503`, pushs `amont`). Lancez-le avec `--gc` ; sous forte charge d'écriture, regroupez ses paquets (`git -C /data/git/overlay repack -a -d -k`, sans jamais supprimer les objets non référencés que Josh garde en cache).
- Toutes les réponses portent `Cache-Control: no-store, private` et `Vary: Authorization`.

## Tests

```bash
cargo test
```

```bash
./tests/e2e.sh
```

`e2e.sh` lance josh-proxy durci dans Docker (ou utilise celui de `JOSH_URL` s'il est déjà lancé), clone `etdej/git-acl-demo` (GitHub, public) sous chaque utilisateur et vérifie l'arbre, l'historique, les références annoncées et les refus. Le banc complet, avec un amont local qui bouge, est `tests/e2e/run.sh` à la racine du dépôt.
