# Constats de l'audit de sécurité — GitFacet / git-acl

État : 9 décembre 2026, commit audité `e22268e`. Méthode : lecture complète du code (`server/`, `cli/`, `dist/`, `.github/workflows/`, `web/`, `tests/`), plus deux mesures sur l'image josh-proxy épinglée. Aucun banc de test n'a été lancé.

**28 constats : 2 critiques, 8 hauts, 14 moyens, 4 bas.** Statut des corrections de la Vague 2 (lot passerelle, distribution et CI) : voir « Statut des corrections » ci-dessous. Contexte : [`threat-model.md`](threat-model.md). Corrections détaillées : [`remediation-plan.md`](remediation-plan.md).

## Lecture

- **Sévérité.** `CRITIQUE` : compromission complète (tout le dépôt, ou la production) par un attaquant peu privilégié. `HAUTE` : fuite ou panne sérieuse, ou défaut de conception à verrouiller avant d'écrire le code. `MOYENNE` : défense en profondeur manquante, ou impact limité. `BASSE` : durcissement.
- **Confiance.** `confirmé` : établi par la lecture seule, sans ambiguïté, ou mesuré. `à confirmer par test` : le raisonnement tient à la lecture mais dépend du comportement de `git` ou de josh ; le test qui tranche est nommé et figure dans la spécification de `tests/e2e/run-security.sh`.
- Les lignes citées sont celles du commit `e22268e`.

## Synthèse

| N° | Sévérité | Confiance | Titre | Zone |
|---|---|---|---|---|
| SEC-01 | CRITIQUE | confirmé (sous condition) | Une PR de fork peut exécuter son code avec écriture sur `main` puis déployer en production | CI/CD |
| SEC-02 | CRITIQUE | confirmé | Usurpation d'identité : seule la partie de l'email avant `@` compte | Passerelle |
| SEC-03 | HAUTE | à confirmer par test | Un push peut greffer un fichier caché désigné par son identifiant | Passerelle |
| SEC-04 | HAUTE | confirmé | Un push épuise la mémoire avant tout contrôle de droits | Passerelle |
| SEC-05 | HAUTE | confirmé | Aucun délai maximal ni borne de concurrence | Passerelle |
| SEC-06 | HAUTE | confirmé | Actions GitHub et CLI Railway non figées | CI/CD |
| SEC-07 | HAUTE | confirmé | Route interne des jetons exposée sur Internet derrière un seul secret statique | Web |
| SEC-08 | HAUTE | confirmé | Jeton d'identité valable 24 h et rejouable d'une passerelle à l'autre | Passerelle, CLI |
| SEC-09 | HAUTE | conception | App GitHub : rien n'empêche de lier l'installation ou le dépôt d'un autre | Web, SaaS |
| SEC-10 | HAUTE | conception | Aucune isolation entre locataires dans l'état de la passerelle | Passerelle, SaaS |
| SEC-11 | MOYENNE | confirmé | 404 avant authentification : on peut deviner quels dépôts existent | Passerelle |
| SEC-12 | MOYENNE | confirmé | `/ready` sans authentification déclenche un appel à josh à chaque requête | Passerelle |
| SEC-13 | MOYENNE | à confirmer par test | Les erreurs de josh sont renvoyées telles quelles au client | Passerelle |
| SEC-14 | MOYENNE | à confirmer par test | Un nom de chemin exotique poussé rend le dépôt inaccessible aux autres | Passerelle |
| SEC-15 | MOYENNE | confirmé (Phase 0) | Une rafale de pushs sature josh (limite de 32 paquets) | Passerelle, josh |
| SEC-16 | MOYENNE | confirmé (mesuré) | josh écoute sur toutes les interfaces, le journal affirme l'inverse | Distribution |
| SEC-17 | MOYENNE | confirmé | `docker-compose.yml` sans aucun durcissement d'exécution | Distribution |
| SEC-18 | MOYENNE | confirmé | Image finale : base josh complète, compte non numérique, pas de sonde | Distribution |
| SEC-19 | MOYENNE | confirmé | Le mode d'identité `dev` peut être exposé sur le réseau | Passerelle |
| SEC-20 | MOYENNE | confirmé | Dossier d'état dans le `/tmp` partagé ; dépôt des règles sans isolation `git` | Passerelle |
| SEC-21 | MOYENNE | confirmé | `git` non durci : redirections, protocoles, jeton hérité par josh | Passerelle, distribution |
| SEC-22 | MOYENNE | confirmé | Jeton : `nbf` ignoré ; clés publiques : taille et type non bornés | Passerelle |
| SEC-23 | MOYENNE | confirmé | Déploiement manuel de n'importe quelle branche, sans environnement protégé | CI/CD |
| SEC-24 | MOYENNE | confirmé | Web : pages ouvertes par défaut, pas d'en-têtes de sécurité, validations trop larges | Web |
| SEC-25 | BASSE | confirmé | Journaux : injection, noms de dossiers cachés, jeton affichable | Passerelle |
| SEC-26 | BASSE | confirmé | Passerelle : divers | Passerelle |
| SEC-27 | BASSE | confirmé | CLI `gfct` : fichiers, retour local, contrôles du jeton | CLI |
| SEC-28 | BASSE | confirmé | Distribution et dépendances : divers | Distribution, CI |

## Statut des corrections

Mise à jour : 9 décembre 2026, branche `t3/wave2a-security-hardening` (lots A, B1–B5, C et F de [`remediation-plan.md`](remediation-plan.md)). Preuve : `tests/e2e/run-security.sh`, 75 scénarios, tous verts ; `T-PUSH-01/02` rouges avant correctif (commit `e54b202`), verts après.

| Statut | Constats |
|---|---|
| Corrigé, prouvé par le banc | SEC-01, 02, 03, 04, 05, 06, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 25, 26, 28 |
| Corrigé côté passerelle (durée de vie 1 h, `nbf`) ; reste la partie CLI | SEC-08 → lot D |
| Hors de ce lot | SEC-07, 24 (web, lot E) ; SEC-27 (CLI, lot D : `T-CLI-01` affiche une note non bloquante pour le dossier en 0700 tant que le lot D n'est pas fusionné) |
| Exigences de conception, sans code en Vague 2 | SEC-09, 10 (les limites prennent déjà une clé extensible au locataire) |

Fuites trouvées par le banc pendant la correction, corrigées dans le même lot :

1. **Demande d'objets non annoncés.** Une demande d'objets dont l'identifiant n'a pas été annoncé à l'identité est refusée (`403`) au lieu d'être relayée.
2. **Corps de l'amont dans le journal.** Un refus de push par l'amont (crochet `pre-receive`) recopiait sa sortie dans le journal de la passerelle ; seul le code d'état est désormais journalisé (`T-FUITE-04`).

Écarts assumés par rapport au plan :

1. Sans droit d'écriture, le corps d'un push est refusé au-delà de 4 Mio (avant toute lecture du reste).
2. La limite de pushs par minute est inactive en mode `dev` (bancs de test).
3. `/ready` ne garde en mémoire que les succès (5 s), jamais les échecs.
4. Le dossier d'état existant est ramené en 0700 au lieu d'être refusé (sauf lien symbolique ou autre propriétaire).
5. Le `docker-compose.yml` n'a plus de mémoire temporaire exécutable pour josh : `/tmp` entier est sans exécution, et `T-CONT-05` prouve que josh fonctionne ainsi.
6. Adresse de plus de 8 Kio : `414` ; en-tête de 1 Mio : connexion fermée ou `431`, la passerelle reste vivante (`T-JWT-15`).
7. La CLI Railway est installée en binaire officiel vérifié par empreinte, et non par `npm` (le paquet télécharge ce binaire sans vérification).
8. `zizmor` (analyse des workflows) tourne hors ligne en CI ; l'exception `RUSTSEC-2024-0449` (`serde_yaml`) est datée et revue le 9 mars 2027 dans `deny.toml`.
9. Image : paquets Alpine de la base josh mis à jour à la construction (`apk upgrade`), 0 vulnérabilité corrigeable au scan `trivy`.

## Ce qui tient

À préserver ; les tests de sécurité doivent le prouver et empêcher toute régression.

1. **Jetons forgés.** Seul RS256 est accepté ([identity.rs:455-472](../../server/crates/gateway/src/identity.rs)) : `alg: none` et HS256 (signature symétrique avec la clé publique) sont refusés. L'identifiant de clé (`kid`) ne sert que de clé de table, jamais dans une adresse ni un chemin. Émetteur et destinataire sont contrôlés.
2. **Aucune donnée du client dans l'adresse josh.** La route est une comparaison exacte sur le chemin brut ([proxy.rs:118-134](../../server/crates/gateway/src/proxy.rs)) : double encodage, `..`, retours chariot et `@<sha><filtre>.git` donnent 404. La tête est toujours 40 caractères hexadécimaux lus chez josh ; le filtre vient des règles, sous liste blanche de caractères ([compile.rs:45-54](../../server/crates/acl/src/compile.rs)).
3. **Objet caché demandé par son identifiant (lecture).** josh est lancé avec les trois réglages `uploadpack.allow*SHA1InWant=false` ([entrypoint.sh:24-30](../../dist/entrypoint.sh)) ; la passerelle le vérifie au démarrage et à chaque annonce et s'arrête sinon ([main.rs:39-65](../../server/crates/gateway/src/main.rs)). Le protocole Git v2 est refusé.
4. **Décompression bornée** ([pktline.rs:249-258](../../server/crates/gateway/src/pktline.rs)) ; autres encodages refusés.
5. **Jeton amont** passé à `git` par l'environnement, jamais en argument de commande ([push.rs:556-563](../../server/crates/gateway/src/push.rs)).
6. **Réponses non mises en cache** : `Cache-Control: no-store, private` et `Vary: Authorization` partout ([proxy.rs:151-156](../../server/crates/gateway/src/proxy.rs)).
7. **Push** : liens symboliques, sous-modules et `.gitmodules` refusés ([push_policy.rs:470-477](../../server/crates/acl/src/push_policy.rs)) ; une seule branche ; options de push refusées ; dépôt temporaire en `0700`, sans crochets ni configuration globale.
8. **Secret interne du web** comparé en temps constant, refus si absent ([route.ts:13-19](../../web/app/api/internal/repo-token/route.ts)).
9. **CLI** : PKCE S256, `state` et `nonce` aléatoires, écoute sur `127.0.0.1` seulement, HTTPS exigé hors boucle locale.
10. **CI** : `ci.yml` tourne sur `pull_request` avec un jeton en lecture seule ; images Docker épinglées par empreinte.

---

## Constats critiques

### SEC-01 — Une PR de fork peut exécuter son code avec écriture sur `main` puis déployer en production

- **Sévérité :** CRITIQUE. **Confiance :** confirmé, sous la condition ci-dessous.
- **Où :** [cd-dist.yml:9-12, 21-22, 30, 34-43, 74-92](../../.github/workflows/cd-dist.yml) ; [cd-railway.yml:10-13, 31, 35-42, 59-87](../../.github/workflows/cd-railway.yml).
- **Défaut.** `cd-dist` se déclenche quand `ci` se termine (`workflow_run`). Le filtre `branches: [main]` porte sur le **nom** de la branche d'origine : une branche `main` dans un fork correspond aussi. Le job ne vérifie que `conclusion == 'success'`. Il récupère ensuite le commit du fork (`head_sha`, l.36) et **exécute son `dist/assemble.sh`** (l.41) avec un jeton qui a `contents: write`, resté dans la configuration `git` du runner.
- **Scénario.**
  1. L'attaquant copie le dépôt, modifie `dist/assemble.sh` sur la branche `main` de sa copie, ouvre une PR.
  2. `ci` tourne sur la PR (le fichier `ci.yml` de la PR peut être vidé pour réussir vite) et se termine en succès.
  3. `cd-dist` démarre dans le dépôt principal, exécute le script de l'attaquant : vol du jeton, ou simple modification du dossier assemblé.
  4. Le job pousse le résultat sur `main` et publie l'artéfact `dist-release`.
  5. `cd-railway` télécharge cet artéfact et le déploie avec `RAILWAY_TOKEN`. L'image de l'attaquant tourne en production avec le jeton amont et les secrets d'identité.
- **Condition.** La CI doit tourner sur les PR de forks : c'est le cas par défaut sur un dépôt public (après approbation d'un mainteneur pour un premier contributeur) ; sur un dépôt privé, seulement si le réglage « exécuter les workflows des PR de forks » est activé. Le dépôt est privé aujourd'hui, l'ouverture est prévue (ticket #12).
- **Impact.** Écriture sur `main`, contrôle de la production, vol de tous les secrets d'exécution.
- **Correction.**
  1. Dans les deux workflows, condition du job : `workflow_run.event == 'push'` **et** `workflow_run.head_branch == 'main'` **et** `workflow_run.head_repository.full_name == github.repository`.
  2. Séparer `cd-dist` en deux jobs : `package` (lecture seule, exécute `assemble.sh`, publie l'artéfact) et `publish` (écriture, ne fait que télécharger l'artéfact et commiter, n'exécute aucun script du dépôt).
  3. `persist-credentials: false` sur tous les `actions/checkout`.
  4. `cd-railway` : `environment: production` avec approbation et restriction à `main` ; secrets `RAILWAY_*` déplacés dans cet environnement (réglage GitHub, à faire par Antoine).

### SEC-02 — Usurpation d'identité : seule la partie de l'email avant `@` compte

- **Sévérité :** CRITIQUE. **Confiance :** confirmé.
- **Où :** [identity.rs:134-145](../../server/crates/gateway/src/identity.rs) (absence de `ORG_DOMAIN` = simple avertissement) ; [identity.rs:218-222](../../server/crates/gateway/src/identity.rs) (`org_id` contrôlé seulement si `OIDC_ORG_ID` est défini) ; [identity.rs:244-256](../../server/crates/gateway/src/identity.rs) (identité = partie locale).
- **Défaut.** Sans `ORG_DOMAIN` ni `OIDC_ORG_ID`, tout email vérifié par l'émetteur est accepté et réduit à ce qui précède `@`. C'est le profil Clerk/Railway : le test de fumée `smoke-clerk` ([verify-dist-and-workflows.sh:113-120](../../tests/ci/verify-dist-and-workflows.sh)) démarre exactement ainsi.
- **Scénario.** `.org/admins.yaml` liste `etienne`. L'attaquant crée un compte chez le même émetteur avec `etienne@domaine-quelconque.tld` (inscription ouverte, ou toute autre application du même émetteur), se connecte avec `gfct`, obtient un jeton valide. La passerelle le reconnaît comme `etienne` : lecture et écriture de tout le dépôt, règles comprises.
- **Variante.** Avec `OIDC_ORG_ID` seul, deux membres de la même organisation Clerk avec des domaines différents (`alice@client.fr`, `alice@prestataire.com`) deviennent la même personne.
- **Impact.** Prise du rôle de n'importe qui, super-admin compris.
- **Correction.**
  1. Refuser de démarrer en `oidc` si ni `ORG_DOMAIN` ni `OIDC_ORG_ID` n'est défini (même traitement que Google aujourd'hui, l.138-140).
  2. Avec `OIDC_ORG_ID` sans `ORG_DOMAIN` : avertissement explicite sur les collisions ; recommander les deux.
  3. Journaliser l'email complet et le `sub` (identifiant stable de l'utilisateur chez l'émetteur) à chaque authentification, pour l'enquête.
  4. SaaS : l'identité devient (locataire, `sub`) ou (locataire, email complet). À trancher dans la suite de l'ADR-006, point 5.

---

## Constats hauts

### SEC-03 — Un push peut greffer un fichier caché désigné par son identifiant

- **Sévérité :** HAUTE. **Confiance :** à confirmer par test (`T-PUSH-01`). Si le test passe au rouge, reclasser en CRITIQUE : c'est une lecture de contenu caché par un simple écrivain.
- **Où :** [push.rs:688-692](../../server/crates/gateway/src/push.rs) (`index-pack --stdin --fix-thin`, sans contrôle que le paquet est complet) ; [push.rs:774](../../server/crates/gateway/src/push.rs) (objet absent → taille 0, accepté) ; [push.rs:805-812](../../server/crates/gateway/src/push.rs) (la ligne `<oid> missing` est ignorée) ; [push.rs:401-413](../../server/crates/gateway/src/push.rs) (récupération **non filtrée** de H dans le même dépôt, après les contrôles) ; [push.rs:659-676](../../server/crates/gateway/src/push.rs) (rejeu par identifiant).
- **Défaut.** Un fichier Git est désigné par l'empreinte de son contenu. Le contrôle du push vérifie *où* l'on écrit, pas que l'on *possède* ce que l'on écrit. Le paquet poussé peut contenir un arbre qui référence un fichier absent. Au moment du contrôle, l'objet manque et passe pour un fichier de taille 0. Ensuite la passerelle récupère H **sans filtre** dans le même dépôt : l'objet caché y arrive, et le rejeu l'inscrit au chemin choisi par l'attaquant.
- **Scénario.** `bob` écrit dans `dev/`. Il connaît l'identifiant du fichier `rh/direction/grille-salaires.md` (ancien accès, clone d'avant un retrait de droits, journal, ou essai de contenus probables).
  1. Il fabrique un commit dont l'arbre contient `dev/vol.md` → cet identifiant, et envoie un paquet sans le fichier.
  2. Le push est accepté ; `main` contient désormais `dev/vol.md` avec le contenu caché.
  3. `git pull` : `bob` lit la grille des salaires.
  - Si l'objet n'existe pas à H, le rejeu échoue (502) : la différence succès/échec permet aussi de **confirmer** un contenu deviné.
- **Limite.** Seuls les fichiers présents dans l'arbre de H sont atteignables (récupération `--depth=1`). Les arbres entiers ne le sont pas (`diff-tree -r` échoue sur un arbre absent).
- **Impact.** Lecture d'un fichier caché par toute identité ayant un droit d'écriture quelque part.
- **Correction.**
  1. Juste après `index-pack`, **avant** toute récupération non filtrée : `git rev-list --objects --missing=print <nouveau> ^<base>` ; toute ligne commençant par `?` = refus (code `format`).
  2. Dans `sizes`, une ligne `missing` devient une erreur, plus une taille 0.
  3. `index-pack --strict` (vérifie les objets) et `--max-input-size`.
  4. Récupérer H non filtré dans un **second** dépôt temporaire, ou après avoir figé la liste des objets autorisés. Le dépôt où l'on contrôle ne doit jamais contenir d'objet caché.

### SEC-04 — Un push épuise la mémoire avant tout contrôle de droits

- **Sévérité :** HAUTE. **Confiance :** confirmé.
- **Où :** [push.rs:147](../../server/crates/gateway/src/push.rs) (corps entier en mémoire, jusqu'à 2 Gio + 1 Mio) ; [push.rs:154-166](../../server/crates/gateway/src/push.rs) et [pktline.rs:241-264](../../server/crates/gateway/src/pktline.rs) (seconde copie, décompressée) ; [push.rs:589](../../server/crates/gateway/src/push.rs) (troisième copie pour `git`) ; [config.rs:29-32](../../server/crates/gateway/src/config.rs) (défaut 2 Gio).
- **Défaut.** Le corps est lu en entier, puis décompressé en entier, puis recopié, **avant** de savoir si l'identité a le moindre droit d'écriture. Rien ne limite le nombre de pushs simultanés.
- **Scénario.** Un membre en lecture seule envoie quelques requêtes `git-receive-pack` compressées : 2 Mo de zéros compressés deviennent 2 Gio en mémoire. Trois requêtes en parallèle suffisent à faire tuer le conteneur par le système. À répéter à volonté.
- **Impact.** Panne du service pour tous, par n'importe quelle identité authentifiée (et par quiconque, combiné à SEC-02).
- **Correction.**
  1. Refuser d'emblée si `Content-Length` dépasse la limite.
  2. Calculer les droits **avant** de lire le corps : sans aucun droit d'écriture, refus immédiat.
  3. Sémaphore : `GITACL_MAX_CONCURRENT_PUSHES` (défaut 2), sinon 503 avec `Retry-After`.
  4. Écrire le corps sur disque en flux, avec plafond, puis le donner à `git index-pack` par fichier ; supprimer les copies.
  5. Défaut de `GITACL_MAX_PUSH_BYTES` ramené à 256 Mio.

### SEC-05 — Aucun délai maximal ni borne de concurrence

- **Sévérité :** HAUTE. **Confiance :** confirmé.
- **Où :** [main.rs:32](../../server/crates/gateway/src/main.rs) (client HTTP sans délai) ; [main.rs:67-77](../../server/crates/gateway/src/main.rs) (serveur sans aucune couche) ; [push.rs:543-605](../../server/crates/gateway/src/push.rs) et [acl_store.rs:702-719, 1028-1044](../../server/crates/gateway/src/acl_store.rs) (sous-processus `git` sans délai ni arrêt à l'abandon) ; [acl_store.rs:274-293](../../server/crates/gateway/src/acl_store.rs) (verrou global `loading`) ; [push.rs:507-511](../../server/crates/gateway/src/push.rs) (nettoyage par `Drop` seulement).
- **Défaut.**
  - Connexions lentes ou muettes gardées indéfiniment ; nombre de connexions illimité.
  - Un josh ou un amont qui ne répond plus bloque l'appel sans fin ; le verrou global des règles reste pris : **toutes** les requêtes attendent.
  - Un client qui coupe pendant un push laisse des processus `git` orphelins.
  - Après un arrêt brutal, `<state_dir>/pushes/*` (qui peut contenir des objets cachés après l'étape 9) n'est jamais nettoyé.
- **Scénario.** Quelques centaines de connexions ouvertes qui envoient un octet par minute ; ou un amont lent pendant un chargement de règles.
- **Impact.** Panne générale, disque rempli, objets cachés laissés sur disque.
- **Correction.** Délais sur le client HTTP (connexion 5 s, lecture inactive 60 s, sans redirection) ; délai et `kill_on_drop(true)` sur chaque `git` ; plafond de connexions simultanées ; délai d'inactivité à la lecture du corps ; purge de `pushes/` au démarrage ; arrêt propre sur `SIGTERM`.

### SEC-06 — Actions GitHub et CLI Railway non figées

- **Sévérité :** HAUTE. **Confiance :** confirmé.
- **Où :** [ci.yml:33-34, 38, 53-54, 58, 69, 77-78, 88-89, 92, 108-109, 112, 125, 138, 140](../../.github/workflows/ci.yml) ; [cd-dist.yml:34, 45, 48, 67](../../.github/workflows/cd-dist.yml) ; [cd-railway.yml:37, 46, 55, 78](../../.github/workflows/cd-railway.yml).
- **Défaut.** Toutes les actions sont désignées par une étiquette que leur auteur peut déplacer (`@v5`, `@v2`…), et `dtolnay/rust-toolchain@master` suit une branche. `npm install -g @railway/cli` prend la dernière version publiée, dans l'étape qui détient `RAILWAY_TOKEN`.
- **Scénario.** Le compte d'un mainteneur d'action ou du paquet npm est compromis ; la version suivante lit `RAILWAY_TOKEN` ou le jeton d'écriture de `cd-dist`.
- **Impact.** Identique à SEC-01, sans action de notre part.
- **Correction.** Épingler chaque action par son empreinte de commit complète (40 caractères), version en commentaire ; version exacte de `@railway/cli` ; mises à jour par Dependabot (`.github/dependabot.yml`).

### SEC-07 — Route interne des jetons exposée sur Internet derrière un seul secret statique

- **Sévérité :** HAUTE (pour la cible SaaS ; aujourd'hui la route ne rend aucun jeton). **Confiance :** confirmé.
- **Où :** [route.ts:13-38](../../web/app/api/internal/repo-token/route.ts) ; [proxy.ts](../../web/proxy.ts) (le filtre d'authentification exclut `api/internal`) ; [github-token.ts:9-14](../../web/lib/server/github-token.ts).
- **Défaut.** Le web est déployé sur Vercel : `/api/internal/repo-token` est joignable par tout Internet. La seule barrière est `INTERNAL_API_SECRET`, sans longueur minimale, sans rotation possible sans coupure, sans protection contre le rejeu, sans limitation de débit. Cette route rendra les jetons GitHub de **tous** les locataires.
- **Scénario.** Le secret fuit (journal, variable d'environnement de prévisualisation Vercel, poste d'un développeur). L'attaquant demande un jeton pour chaque dépôt enregistré, avec un `user_id` membre (les identifiants Clerk ne sont pas secrets).
- **Impact.** Lecture et écriture de tous les dépôts clients.
- **Correction.**
  1. Aujourd'hui : refuser un secret de moins de 32 caractères ; accepter deux secrets (`INTERNAL_API_SECRET` et `INTERNAL_API_SECRET_PREVIOUS`) pour la rotation ; réponse 404 si la route n'est pas activée.
  2. Cible : requête signée (HMAC-SHA256 sur horodatage + corps, fenêtre de 60 s, numéro unique anti-rejeu) ; secrets distincts par environnement ; jamais de secret de production dans les prévisualisations.
  3. Mieux : émettre les jetons d'installation dans la passerelle (qui détiendrait la clé de l'App), le web ne gardant que la base. Décision d'architecture à prendre avant d'écrire `github-token.ts`.

### SEC-08 — Jeton d'identité valable 24 h et rejouable d'une passerelle à l'autre

- **Sévérité :** HAUTE en SaaS, MOYENNE en mono-tenant. **Confiance :** confirmé.
- **Où :** [identity.rs:25-29](../../server/crates/gateway/src/identity.rs) (`DEFAULT_MAX_LIFETIME` = 86 400 s) ; [identity.rs:124-130](../../server/crates/gateway/src/identity.rs) (le destinataire accepté est le client public de la CLI) ; [proxy.rs:323-334](../../server/crates/gateway/src/proxy.rs) (document de découverte).
- **Défaut.** Le jeton prouve « cette personne s'est connectée avec le client de la CLI », pas « pour cette passerelle ». Toute passerelle qui annonce le même émetteur et le même client reçoit un jeton valable ailleurs. L'ADR-005 annonçait 1 h au plus ; le code accepte 24 h.
- **Scénario.** L'attaquant monte `https://git-gitfacet.example` qui publie le document de découverte de la vraie passerelle (valeurs publiques). Il convainc une victime de lancer `gfct auth login --url` vers ce site. L'écran de connexion affiché est le vrai. `git` envoie ensuite le jeton au faux site, qui le rejoue sur la vraie passerelle pendant 24 h.
- **Impact.** Usurpation de la victime pendant la durée de vie du jeton.
- **Correction.**
  1. Défaut de `OIDC_MAX_LIFETIME_SECS` ramené à 3 600 ; la valeur 86 400 reste possible, explicitement.
  2. `gfct` : afficher l'émetteur et demander confirmation à la première connexion vers un nouvel hôte ; ne jamais envoyer un jeton à un hôte autre que celui pour lequel il a été obtenu (déjà le cas par l'assistant d'identifiants, à tester).
  3. Cible : un client OAuth par passerelle, ou échange du jeton d'identité contre un jeton court signé pour la passerelle (`aud` = adresse de la passerelle).

### SEC-09 — App GitHub : rien n'empêche de lier l'installation ou le dépôt d'un autre

- **Sévérité :** HAUTE. **Confiance :** défaut de conception ; le code n'existe pas encore.
- **Où :** [0001_workspaces.sql:12-20](../../web/db/migrations/0001_workspaces.sql) ; [github-token.ts](../../web/lib/server/github-token.ts) ; absence de `/api/github/webhook`.
- **Défauts du schéma actuel.**
  1. `github_app_installation_id` est une simple colonne : rien ne garde la preuve que le locataire administre cette installation.
  2. `github_repo` est unique globalement : le premier locataire qui enregistre `acme/secret` le bloque pour son vrai propriétaire (accaparement), et saura qu'il existe si l'enregistrement échoue.
  3. Le dépôt est identifié par son nom, pas par son numéro GitHub : après un renommage ou un transfert, un autre peut recréer le nom et hériter de l'association.
- **Scénario à interdire.** GitHub renvoie l'utilisateur vers `…/setup?installation_id=123` après l'installation. Si le web enregistre ce numéro tel quel, un attaquant appelle la même adresse avec le numéro d'installation d'une autre organisation (les numéros se suivent) et obtient des jetons pour ses dépôts.
- **Exigences (cahier des charges, voir le plan § 7).**
  1. **Liaison d'une installation.** Session Clerk avec rôle d'administrateur de l'organisation ; paramètre `state` signé, lié à l'utilisateur, à l'organisation et à une durée ; connexion GitHub de l'utilisateur (jeton « utilisateur vers serveur ») ; `GET /user/installations` (toutes les pages) doit contenir le numéro ; puis `GET /user/installations/{id}/repositories` doit contenir le dépôt avec `permissions.admin = true`. **Jamais** de liaison à partir du seul paramètre d'URL ni d'un webhook. Le jeton utilisateur est jeté aussitôt.
  2. **Schéma.** Table `github_installations(installation_id, workspace_id, account_id, account_login, verified_by, verified_at, suspended_at)` ; `workspace_repos` gagne `github_repo_id bigint` (numéro stable) ; l'unicité porte sur `github_repo_id`, et n'est accordée qu'après preuve.
  3. **Jetons d'installation.** Demandés avec `repository_ids: [<id>]` (un seul dépôt) et `permissions: {contents: write, metadata: read}` ; gardés en mémoire seulement, clé (locataire, dépôt) ; durée d'usage ≤ 50 min ; jamais journalisés ni écrits en base.
  4. **Webhook `/api/github/webhook`.** Signature `X-Hub-Signature-256` vérifiée par HMAC-SHA256 sur le **corps brut**, comparaison en temps constant, refus si secret absent ; dédoublonnage par `X-GitHub-Delivery` ; liste blanche d'événements (`installation`, `installation_repositories`, `repository`) ; un webhook peut **retirer** un accès (désinstallation, suspension, dépôt retiré, renommé, transféré), jamais en créer.

### SEC-10 — Aucune isolation entre locataires dans l'état de la passerelle

- **Sévérité :** HAUTE. **Confiance :** défaut de conception ; sans effet en mono-tenant.
- **Où :** [acl_store.rs:274-293](../../server/crates/gateway/src/acl_store.rs) (caches indexés par tête, arbre, ou (tête, identité)) ; [proxy.rs:40](../../server/crates/gateway/src/proxy.rs) (table des annonces) ; [push.rs:514-539](../../server/crates/gateway/src/push.rs) (`<state_dir>/pushes/`) ; [acl_store.rs:683-700](../../server/crates/gateway/src/acl_store.rs) (`<state_dir>/acl.git` unique).
- **Défaut.** Aucune clé ne porte le locataire. Deux dépôts de deux organisations partageraient caches de règles, vues calculées, table des annonces et dépôt des règles. L'identité `alice` du locataire A serait l'`alice` du locataire B.
- **Scénario.** Deux dépôts issus du même modèle ont le même commit de tête : la vue calculée pour `alice` chez A est servie à `alice` chez B.
- **Exigences.**
  1. Toute clé de cache commence par l'identifiant du locataire (`TenantContext.id` de l'ADR-003).
  2. Un processus josh, un dossier de cache (`/cache/josh/<id>`) et un dossier d'état par locataire, en `0700` ; jamais de josh partagé.
  3. L'identité est toujours le couple (locataire, personne).
  4. Dépôt inconnu, dépôt d'un autre locataire et dépôt sans droit donnent **la même réponse** (voir SEC-11).
  5. Bornes de ressources par locataire (mémoire, pushs simultanés, disque) : un locataire ne doit pas pouvoir affamer les autres.
  6. Test obligatoire avant mise en service : deux locataires, mêmes noms d'utilisateurs, mêmes têtes, aucune fuite croisée.

---

## Constats moyens

### SEC-11 — 404 avant authentification : on peut deviner quels dépôts existent

- **Sévérité :** MOYENNE (basse en mono-tenant, haute en SaaS). **Confiance :** confirmé.
- **Où :** [proxy.rs:263-270](../../server/crates/gateway/src/proxy.rs).
- **Défaut.** Un chemin inconnu donne 404 sans jeton ; le dépôt servi donne 401. La différence révèle le nom du dépôt à un anonyme. Le catalogue de scénarios (L13) demande pourtant « 404 **après** authentification ».
- **Scénario.** En SaaS, parcourir `/<org>/<repo>.git/info/refs` sans jeton : 401 = le dépôt existe.
- **Correction.** Pour toute adresse qui a la forme d'un service Git (`…/info/refs`, `…/git-upload-pack`, `…/git-receive-pack`), authentifier d'abord (401 pour un anonyme), répondre 404 ensuite. En SaaS, même réponse pour « inconnu » et « pas à vous ».

### SEC-12 — `/ready` sans authentification déclenche un appel à josh à chaque requête

- **Sévérité :** MOYENNE. **Confiance :** confirmé.
- **Où :** [proxy.rs:344-363](../../server/crates/gateway/src/proxy.rs).
- **Défaut.** Chaque appel anonyme à `/ready` lit la tête chez josh, qui peut interroger l'amont avec le jeton de service.
- **Scénario.** Quelques milliers de requêtes par seconde sur `/ready` : josh saturé, quota de l'API GitHub consommé.
- **Correction.** Garder le résultat 5 s en mémoire ; ne jamais lancer deux sondes en même temps.

### SEC-13 — Les erreurs de josh sont renvoyées telles quelles au client

- **Sévérité :** MOYENNE. **Confiance :** à confirmer par test (`T-FUITE-03`).
- **Où :** [proxy.rs:528-538](../../server/crates/gateway/src/proxy.rs).
- **Défaut.** Sur `git-upload-pack`, le code et le corps de la réponse de josh sont relayés quel que soit le code. Un message d'erreur de josh peut contenir le filtre (donc des noms de dossiers cachés), l'adresse de l'amont ou un chemin interne.
- **Scénario.** Provoquer une erreur de josh (demande d'objets mal formée après une annonce valide) et lire le corps.
- **Correction.** Si le code de josh n'est pas 200 : journaliser, renvoyer la réponse générique 502 de la passerelle ([proxy.rs:183-189](../../server/crates/gateway/src/proxy.rs)).

### SEC-14 — Un nom de chemin exotique poussé rend le dépôt inaccessible aux autres

- **Sévérité :** MOYENNE. **Confiance :** à confirmer par test (`T-PUSH-03`).
- **Où :** [compile.rs:45-54, 150-177](../../server/crates/acl/src/compile.rs) ; [periods.rs:379](../../server/crates/acl/src/periods.rs) ; [proxy.rs:212-218](../../server/crates/gateway/src/proxy.rs) ; aucun contrôle correspondant dans [push_policy.rs](../../server/crates/acl/src/push_policy.rs).
- **Défaut.** Le filtre n'accepte que `[A-Za-z0-9._/-]`. Le push, lui, accepte un `.permissions` dans un dossier nommé avec un espace ou un accent, ou le déplacement d'un fichier ainsi nommé vers un dossier fermé. Dès lors le filtre de toute identité concernée ne se compile plus : 500 « règles non compilables ».
- **Scénario.** `alice`, admin de `dev/`, pousse `dev/à voir/.permissions`. Tous les non-admins reçoivent 500 jusqu'à ce qu'un super-admin corrige.
- **Correction.** Au push, refuser (code `format`) tout `.permissions` dont le dossier ne passe pas `compile::check`, et tout déplacement vers un dossier plus fermé d'un fichier dont le chemin ne le passe pas. Test unitaire : toute règle acceptée au push se compile.

### SEC-15 — Une rafale de pushs sature josh (limite de 32 paquets)

- **Sévérité :** MOYENNE. **Confiance :** confirmé par la Phase 0 (scénario 19).
- **Où :** josh-proxy r26.08.28 ; [entrypoint.sh:68-69](../../dist/entrypoint.sh) (`--gc` : regroupement au démarrage puis toutes les 60 min) ; ticket #16.
- **Défaut.** Chaque push ajoute deux paquets au dépôt interne de josh. Au-delà de 32, tout push échoue côté client **alors qu'il est arrivé dans l'amont**. Seize pushs en moins d'une heure suffisent.
- **Scénario.** Un écrivain pousse 17 fois de suite : plus personne ne peut pousser jusqu'au prochain regroupement ou redémarrage.
- **Correction.** Tâche de fond dans le mode tout-en-un : compter les paquets et lancer le regroupement mesuré sûr en Phase 0 (`git repack -d -n -l --cruft --no-write-bitmap-index` avec `GIT_ALTERNATE_OBJECT_DIRECTORIES`, jamais `repack -a -d`) au-delà de 16 ; limite de pushs par identité et par minute ; `/ready` passe à 503 au-delà de 28.

### SEC-16 — josh écoute sur toutes les interfaces, le journal affirme l'inverse

- **Sévérité :** MOYENNE. **Confiance :** confirmé par mesure (`netstat` dans l'image épinglée : `:::18000`). josh-proxy n'a aucune option d'adresse d'écoute.
- **Où :** [entrypoint.sh:68-71](../../dist/entrypoint.sh).
- **Défaut.** josh est joignable par tout ce qui atteint le conteneur sur le port 18000 : autres conteneurs du même réseau Docker, autres services du même projet Railway, autres pods. josh n'applique aucune règle `.permissions`. Le journal écrit `127.0.0.1`.
- **Scénario.** Un service voisin compromis parle à josh : si le dépôt amont est public ou si un jeton de service a fuité, il lit tout sans filtre ; dans tous les cas il atteint l'interface de requêtes et les pages de josh.
- **Correction.** Lancer josh avec `--require-auth` quand un jeton amont est configuré ; corriger le journal ; documenter « ne publier que le port de la passerelle » ; test `T-CONT-04` (le port 18000 n'est pas publié ; sans jeton, josh répond 401). À terme : josh dans un conteneur à part sur un réseau interne (mode composé).

### SEC-17 — `docker-compose.yml` sans aucun durcissement d'exécution

- **Sévérité :** MOYENNE. **Confiance :** confirmé ; le niveau de journal par défaut de josh reste à mesurer.
- **Où :** [docker-compose.yml:45-58](../../dist/docker-compose.yml) et l'ensemble du fichier.
- **Défaut.** Aucun service n'a `read_only`, `cap_drop`, `security_opt: no-new-privileges`, `tmpfs`, limite de mémoire ou de processus, ni sonde de santé. Le service `josh` n'a pas `RUST_LOG` : d'après le commentaire du Dockerfile (l.36), josh journalise alors tout, ce qui peut inclure les en-têtes d'authentification.
- **Correction.** Ajouter ces réglages aux deux profils ; `RUST_LOG=info` et `init: true` sur `josh`.

### SEC-18 — Image finale : base josh complète, compte non numérique, pas de sonde

- **Sévérité :** MOYENNE. **Confiance :** confirmé.
- **Où :** [Dockerfile:16, 24, 28-29, 34](../../dist/Dockerfile).
- **Défaut.**
  - L'image finale est l'image josh entière (Alpine 3.22, `git`, superviseur s6, interpréteur de commandes) : ses failles sont les nôtres, et leur correction dépend du rythme de josh.
  - `USER git` est un nom : les orchestrateurs qui exigent « non-root » (`runAsNonRoot`) ne peuvent pas le vérifier.
  - Pas de `HEALTHCHECK`. Fichiers à bit « setuid » non retirés.
  - `apk add musl-dev` sans version (étape de construction seulement).
- **Correction.** `USER 2001:2001` ; `HEALTHCHECK` sur `/healthz` ; retrait des bits setuid/setgid ; analyse `trivy` en CI avec liste d'exceptions datée ; suivre les versions de josh (r26.12.04 existe).

### SEC-19 — Le mode d'identité `dev` peut être exposé sur le réseau

- **Sévérité :** MOYENNE. **Confiance :** confirmé.
- **Où :** [main.rs:27-31](../../server/crates/gateway/src/main.rs) ; [identity.rs:329-340](../../server/crates/gateway/src/identity.rs) ; [entrypoint.sh:33-35, 58](../../dist/entrypoint.sh).
- **Défaut.** En `dev`, le nom d'utilisateur fait foi. La passerelle écoute alors sur `0.0.0.0` avec un simple avertissement.
- **Scénario.** Un déploiement de démonstration laissé en `dev` : `git clone https://etienne:x@hote/…` donne tout le dépôt.
- **Correction.** En `dev`, refuser de démarrer si l'adresse d'écoute n'est pas locale, sauf `GITACL_DEV_ALLOW_REMOTE=1` (utilisé par les bancs et les tests de fumée en conteneur).

### SEC-20 — Dossier d'état dans le `/tmp` partagé ; dépôt des règles sans isolation `git`

- **Sévérité :** MOYENNE hors conteneur, BASSE en conteneur. **Confiance :** confirmé.
- **Où :** [config.rs:111-113](../../server/crates/gateway/src/config.rs) ; [acl_store.rs:683-719](../../server/crates/gateway/src/acl_store.rs).
- **Défaut.** Défaut `/tmp/git-acl`, créé sans droits explicites, sans vérifier le propriétaire. Les commandes `git` de `acl.git` lisent la configuration globale et système et n'ont pas `core.hooksPath=/dev/null` (contrairement aux dépôts de push).
- **Scénario.** Sur une machine partagée, un autre compte crée `/tmp/git-acl/acl.git` avant le premier démarrage, avec une configuration qui exécute une commande : exécution de code sous le compte de la passerelle, qui détient le jeton amont.
- **Correction.** Créer en `0700`, vérifier propriétaire et droits, refuser un lien symbolique ; un seul constructeur de commande `git` durci pour les deux dépôts.

### SEC-21 — `git` non durci : redirections, protocoles, jeton hérité par josh

- **Sévérité :** MOYENNE. **Confiance :** confirmé.
- **Où :** [entrypoint.sh:24-30, 45-47, 68-69](../../dist/entrypoint.sh) ; [push.rs:543-566](../../server/crates/gateway/src/push.rs) ; [acl_store.rs:702-719](../../server/crates/gateway/src/acl_store.rs).
- **Défaut.**
  - Ni la passerelle ni josh ne désactivent les redirections HTTP (`http.followRedirects`) ni les protocoles `file` et `ext` : une redirection de l'amont emporterait l'en-tête d'autorisation vers un autre hôte.
  - `GITACL_UPSTREAM_TOKEN`, `GITHUB_TOKEN` et `OIDC_CLI_CLIENT_SECRET` sont exportés à josh et à tous ses sous-processus, qui n'en ont pas besoin.
  - Les sous-processus `git` de la passerelle héritent de tout l'environnement.
- **Correction.** Trois réglages de plus dans `GIT_CONFIG_*` (`http.followRedirects=false`, `protocol.file.allow=never`, `protocol.ext.allow=never`) ; `GIT_ALLOW_PROTOCOL=http:https` ; josh lancé par `env -u` sans ces variables ; `env_clear()` puis liste blanche pour les `git` de la passerelle.

### SEC-22 — Jeton : `nbf` ignoré ; clés publiques : taille et type non bornés

- **Sévérité :** MOYENNE. **Confiance :** confirmé.
- **Où :** [identity.rs:171-183](../../server/crates/gateway/src/identity.rs) (`Claims` sans `nbf`) ; [identity.rs:491-494](../../server/crates/gateway/src/identity.rs) ; [identity.rs:374-427](../../server/crates/gateway/src/identity.rs).
- **Défaut.**
  - Un jeton daté dans le futur (`nbf`, « pas valable avant ») est accepté.
  - Les réponses de découverte et de clés sont lues sans taille maximale, redirections suivies.
  - Toute clé du JWKS est chargée, quel que soit son type ou sa taille.
  - Le verrou de rafraîchissement est tenu pendant l'appel réseau ; pendant les 30 s de délai, un `kid` inconnu donne 503 : une rafale de faux jetons peut retarder la prise en compte d'une rotation de clés.
- **Correction.** Contrôler `nbf` (tolérance 60 s) ; réponse limitée à 1 Mio, sans redirection ; ne garder que les clés RSA de signature d'au moins 2 048 bits, 16 au plus ; `kid` inconnu pendant le délai → 401 si les clés ont été chargées il y a moins de 30 s.

### SEC-23 — Déploiement manuel de n'importe quelle branche, sans environnement protégé

- **Sévérité :** MOYENNE. **Confiance :** confirmé.
- **Où :** [cd-railway.yml:14-19, 31, 44-53](../../.github/workflows/cd-railway.yml) ; [cd-dist.yml:13-19](../../.github/workflows/cd-dist.yml).
- **Défaut.** Toute personne ayant le droit d'écriture sur le dépôt peut lancer `cd-railway` à la main sur une branche quelconque : la branche est assemblée et déployée en production. L'artéfact passé de `cd-dist` à `cd-railway` n'a ni empreinte vérifiée ni attestation d'origine.
- **Correction.** Refuser le déclenchement manuel hors `refs/heads/main` ; environnement `production` protégé ; empreinte SHA-256 de l'artéfact calculée par `cd-dist` et vérifiée par `cd-railway`.

### SEC-24 — Web : pages ouvertes par défaut, pas d'en-têtes de sécurité, validations trop larges

- **Sévérité :** MOYENNE. **Confiance :** confirmé.
- **Où :** [proxy.ts](../../web/proxy.ts) ; [next.config.ts](../../web/next.config.ts) ; [repo-token.ts:25](../../web/lib/repo-token.ts) ; [0001_workspaces.sql:5-8, 16](../../web/db/migrations/0001_workspaces.sql) ; [git-token/page.tsx:38](../../web/app/git-token/page.tsx) ; [package.json](../../web/package.json) ; [ci.yml](../../.github/workflows/ci.yml).
- **Défaut.**
  1. `clerkMiddleware()` ne protège rien par défaut : chaque page doit penser à appeler `auth.protect()`. Une page oubliée est publique.
  2. Aucun en-tête de sécurité : pas de politique de contenu (CSP), pas d'interdiction d'affichage dans un cadre, pas de `Strict-Transport-Security`. `/git-token` affiche un jeton d'identité dans la page.
  3. L'expression qui valide un dépôt, en TypeScript comme en SQL, accepte `..` et `.` comme propriétaire ou nom.
  4. `workspaces.slug` n'a ni format ni mots réservés (`api`, `healthz`, `ready`, `.well-known`) alors qu'il deviendra un segment d'adresse.
  5. `cn` (^0.5.2) est un petit paquet tiers peu connu, importé par tous les composants (`web/components/ui/*`, `web/lib/utils.ts`) et donc exécuté en production, avec une plage de versions ouverte. `shadcn` est un outil de génération de code rangé dans les dépendances d'exécution.
  6. `web/` n'est ni compilé, ni testé, ni analysé par la CI.
  7. `/git-token` affiche le texte brut d'une erreur.
- **Correction.** Protection par défaut avec liste de routes publiques ; en-têtes dans `next.config.ts` ; expressions resserrées ; contrainte et mots réservés sur `slug` (nouvelle migration) ; `cn` remplacé par la fonction locale habituelle (`clsx` + `tailwind-merge`) dans `web/lib/utils.ts`, `shadcn` en dépendance de développement ; job CI `web`.

---

## Constats bas

### SEC-25 — Journaux : injection, noms de dossiers cachés, jeton affichable

- **Où :** [identity.rs:468](../../server/crates/gateway/src/identity.rs) et [proxy.rs:274](../../server/crates/gateway/src/proxy.rs) (le `kid` du jeton, choisi par l'attaquant, est écrit tel quel : retours à la ligne et séquences de terminal possibles) ; [config.rs:9-27](../../server/crates/gateway/src/config.rs) (`Debug` sur `Config`, qui contient l'en-tête d'autorisation amont) ; [proxy.rs:375, 510](../../server/crates/gateway/src/proxy.rs) (filtre complet au journal, donc noms des dossiers cachés) ; [acl_store.rs:862-866](../../server/crates/gateway/src/acl_store.rs) (corps de josh non tronqué).
- **Correction.** Type `Secret` dont l'affichage rend `***` ; texte non fiable écrit avec `{:?}` et tronqué à 200 caractères ; filtre remplacé par sa longueur et son empreinte au niveau `info` (texte complet au niveau `debug`) ; corps de josh tronqué à 300 caractères partout.

### SEC-26 — Passerelle : divers

1. [proxy.rs:309-321](../../server/crates/gateway/src/proxy.rs) : sans `PUBLIC_URL`, le document de découverte reprend l'en-tête `Host` du client. Exiger `PUBLIC_URL` en `oidc`.
2. [proxy.rs:327](../../server/crates/gateway/src/proxy.rs) : `bearer_methods_supported: ["header"]` alors que la passerelle n'accepte que Basic.
3. [proxy.rs:332-334](../../server/crates/gateway/src/proxy.rs) : `gitfacet_cli_client_secret` est publié sans authentification. Acceptable seulement pour un client « application de bureau » dont le secret n'en est pas un (Google) ; l'écrire dans la documentation et avertir au démarrage.
4. [acl_store.rs:755-773](../../server/crates/gateway/src/acl_store.rs) : lecture des fichiers de règles sans taille maximale (le push limite à 64 Kio, pas un commit fait directement dans l'amont).
5. [identity.rs:193-257](../../server/crates/gateway/src/identity.rs) : additions sur `exp` et `iat` sans garde contre le dépassement.
6. [push.rs:860-877](../../server/crates/gateway/src/push.rs) : l'auteur et le signataire du commit poussé ne sont pas rapprochés de l'identité ; on peut signer un commit du nom d'un autre. Ajouter une ligne `Pushed-By:` ou refuser un email d'auteur étranger (décision produit).
7. [main.rs:74-76](../../server/crates/gateway/src/main.rs) : arrêt propre sur `Ctrl-C` seulement, pas sur `SIGTERM`.

### SEC-27 — CLI `gfct` : fichiers, retour local, contrôles du jeton

1. [store.rs:63-83](../../cli/src/store.rs) : dossier de configuration créé sans `0700` ; fichier temporaire au nom prévisible, ouvert sans `create_new` ni refus des liens symboliques ; droits non contrôlés à la lecture.
2. [login.rs:417-459](../../cli/src/login.rs) : une requête locale mal formée, ou avec un mauvais `state`, **interrompt la connexion** (l.428, 443) : n'importe quelle page web ouverte peut la faire échouer. Le paramètre `error` est traité avant la vérification de `state` (l.438-442) et son texte s'affiche au terminal. `read_line` sans limite (l.421).
3. [login.rs:112-122, 325-330](../../cli/src/login.rs) : la CLI contrôle `nonce` et `aud`, pas `iss` ni `exp`.
4. [login.rs:87-92](../../cli/src/login.rs) : redirections HTTP suivies, HTTPS non imposé au client HTTP.
5. [login.rs:227](../../cli/src/login.rs) : l'adresse de renouvellement lue dans `hosts.json` est utilisée sans revalidation.
6. [credential.rs:93-94](../../cli/src/credential.rs) : `username=` et `password=` écrits vers `git` sans refuser les retours à la ligne.
7. Pas de verrou de fichier pendant un renouvellement : deux `git` simultanés peuvent s'écraser.
- **Correction.** Voir le plan § 5.

### SEC-28 — Distribution et dépendances : divers

1. [.dockerignore](../../.dockerignore) : n'exclut pas `**/.env*`.
2. [assemble.sh:46](../../dist/assemble.sh) : copie `server/crates` avec les clés RSA de test (`tests/fixtures/*.pem`) dans `dist/release` : à déclarer dans la liste d'exceptions des détecteurs de secrets.
3. [versions.env](../../dist/versions.env) : cite un workflow `cd-image.yml` qui n'existe pas.
4. `serde_yaml` (0.9.34+deprecated) n'est plus maintenu : alerte attendue des outils d'audit.
5. josh-proxy épinglé en r26.08.28 ; r26.12.04 existe.
6. Aucun `CODEOWNERS`, aucun Dependabot, aucune protection de branche décrite dans le dépôt.
7. La CLI n'est pas analysée par `clippy` en CI.
