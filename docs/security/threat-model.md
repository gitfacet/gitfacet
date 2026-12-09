# Modèle de menaces — GitFacet / git-acl

État : 9 décembre 2026, commit audité `e22268e` (branche `main`). Vague 1 : audit et spécification, aucun code modifié.

Ce document dit ce qu'il faut protéger, contre qui, et où passent les frontières de confiance. Les défauts trouvés sont dans [`audit-findings.md`](audit-findings.md) (références `SEC-xx`), les corrections dans [`remediation-plan.md`](remediation-plan.md).

## 1. Vocabulaire

| Terme | Sens |
|---|---|
| Passerelle | Le binaire `git-acl-gateway` (`server/crates/gateway`). Seul point d'entrée des clients `git`. |
| josh-proxy (« josh ») | Serveur tiers qui calcule une vue filtrée d'un dépôt Git. Il détient une copie complète du dépôt. |
| Amont | Le dépôt Git complet (GitHub en production). |
| Tête H | Le dernier commit de `main` dans l'amont au moment de la requête. |
| Filtre | L'expression josh qui décrit ce qu'une identité a le droit de voir. Calculée par la passerelle, jamais fournie par le client. |
| Jeton d'identité | Jeton signé par le fournisseur d'identité de l'entreprise (norme OpenID Connect, « OIDC »). Format JWT : trois blocs en base64, dont une signature. |
| JWKS | Liste des clés publiques de l'émetteur, servant à vérifier la signature des jetons. |
| Locataire (tenant) | Une organisation cliente et ses dépôts, dans l'offre hébergée. « Multi-tenant » : plusieurs locataires sur le même service. |
| OSS mono-tenant | L'image Docker distribuée : une instance sert un seul dépôt d'une seule organisation. |
| SaaS multi-tenant | L'offre hébergée prévue : `https://git.gitfacet.com/<org>/<repo>.git`, plusieurs organisations sur la même instance. |
| App GitHub | Application GitHub publique `gitfacet` que chaque client installe sur ses dépôts. Une « installation » est identifiée par un numéro (`installation_id`). |
| CI/CD | Les automatismes GitHub Actions qui testent (`ci.yml`) puis publient et déploient (`cd-dist.yml`, `cd-railway.yml`). |
| DoS | Déni de service : rendre le service indisponible. |

## 2. Actifs sensibles

| N° | Actif | Où il vit | Conséquence d'une compromission |
|---|---|---|---|
| A1 | Contenu caché du dépôt (fichiers, noms de dossiers, historique hors période d'accès) | Amont ; cache de josh (`/tmp/josh-data`) ; dépôts temporaires de push (`<state_dir>/pushes/*`) ; dépôt des règles (`<state_dir>/acl.git`) | Fuite de données confidentielles : c'est la promesse du produit. |
| A2 | Intégrité de `main` et des règles (`.permissions`, `.org/`) | Amont | Escalade de droits, écrasement de dossiers cachés, sabotage. |
| A3 | Jeton de service amont (`GITACL_UPSTREAM_TOKEN`, demain jetons d'installation de l'App GitHub) | Variables d'environnement de la passerelle et de josh ; mémoire vive | Lecture et écriture de tout le dépôt, hors de tout contrôle. |
| A4 | Jetons des utilisateurs (jeton d'identité, jeton de rafraîchissement) | `~/.config/gitfacet/hosts.json` côté poste ; en-tête `Authorization` côté passerelle | Usurpation d'une personne jusqu'à expiration (24 h aujourd'hui), plus longtemps avec le jeton de rafraîchissement. |
| A5 | Secrets de la chaîne de déploiement (`RAILWAY_TOKEN`, jeton `GITHUB_TOKEN` avec écriture sur `main`) | GitHub Actions | Prise de contrôle de la production et de tous les autres actifs. |
| A6 | Secrets du web (`INTERNAL_API_SECRET`, clé secrète Clerk, URL de base Postgres, demain clé privée et secret de webhook de l'App GitHub) | Variables Vercel et Railway | Émission de jetons GitHub pour tous les locataires. |
| A7 | Clé de vérification des identités (JWKS de l'émetteur) et configuration d'identité (`OIDC_*`, `ORG_DOMAIN`) | Mémoire de la passerelle ; variables d'environnement | Acceptation de faux jetons. |
| A8 | Disponibilité de la passerelle et de josh | Conteneur | Plus personne ne peut cloner ni pousser. |
| A9 | Association locataire ↔ dépôt ↔ installation GitHub | Postgres (`workspaces`, `workspace_repos`) | Un locataire lit ou écrit le dépôt d'un autre. |
| A10 | Journaux | Sortie standard du conteneur, hébergeur | Fuite de noms de dossiers cachés, d'adresses internes, voire de jetons. |

## 3. Acteurs

| Acteur | Ce qu'il a | Ce qu'il veut |
|---|---|---|
| Anonyme sur Internet | L'adresse de la passerelle | Lire un dépôt, faire tomber le service, deviner quels dépôts existent. |
| Titulaire d'un compte chez l'émetteur, hors de l'organisation | Un jeton d'identité valide, signé par le bon émetteur | Se faire passer pour un membre. |
| Membre sans droit ou en lecture seule | Une identité valide, zéro ou peu de droits | Lire un dossier caché, écrire hors de ses droits, provoquer une panne. |
| Membre avec droit d'écriture ou admin d'un dossier | Droit d'écrire quelque part | Obtenir un contenu caché ailleurs, bloquer les autres. |
| Ancien membre | Un clone ancien, les identifiants (SHA) d'objets qu'il a vus, un jeton pas encore expiré | Continuer à lire. |
| Locataire malveillant (SaaS) | Un compte légitime dans sa propre organisation | Lire, écrire ou détecter le dépôt d'une autre organisation. |
| Contributeur externe (dépôt du projet public) | Le droit d'ouvrir une demande de fusion (PR) depuis une copie (fork) | Faire exécuter son code par la chaîne de déploiement. |
| Voisin réseau | Un autre conteneur ou service sur le même réseau privé | Parler directement à josh ou à la route interne du web. |
| Utilisateur local du poste ou de la machine hôte | Un compte Unix sur la même machine | Lire `hosts.json`, piéger `/tmp`. |
| Dépendance compromise | Une action GitHub, un paquet npm, une image de base | Voler les secrets de la CI ou s'installer dans l'image. |

Non retenus comme attaquants : l'opérateur de l'instance (il a déjà tous les secrets), GitHub, le fournisseur d'identité, l'hébergeur.

## 4. Frontières de confiance

### 4.1 OSS mono-tenant (image distribuée)

```text
[poste utilisateur]            [conteneur git-acl]                                   [tiers]
 git + gfct  ──F1: HTTPS──▶  passerelle ──F2: HTTP local──▶ josh-proxy ──F3: HTTPS──▶ GitHub
 hosts.json                    │   ▲                          cache complet
     │                         │   └─F4: git en sous-processus (dépôts temporaires)
     └────F5: HTTPS───────────────────────────────────────────────────────────────▶ émetteur OIDC
                               └─F5: HTTPS (découverte, JWKS)──────────────────────▶ émetteur OIDC
```

| Frontière | Ce qui la traverse | Règle |
|---|---|---|
| F1 client → passerelle | Chemin d'URL, en-têtes, corps Git (annonce, demande d'objets, paquet poussé), jeton | **Tout est hostile.** Rien de ce que le client envoie ne doit entrer dans l'adresse josh, dans un argument de commande ou dans un nom de fichier. |
| F2 passerelle → josh | Adresse `/<dépôt>.git@<H><filtre>.git`, jeton de service | La passerelle est la seule cliente légitime de josh. josh n'a aucun contrôle d'accès propre : quiconque lui parle avec le jeton de service lit tout. |
| F3 josh → amont | Jeton de service | Sortie seulement, vers l'hôte configuré, sans redirection. |
| F4 passerelle → `git` | Objets Git reçus d'un client, arbres, noms de chemins | Les objets poussés sont hostiles : noms de chemins, liens symboliques, identifiants d'objets absents du paquet, tailles. |
| F5 → émetteur OIDC | Découverte, JWKS | HTTPS exigé ; réponses bornées en taille et en temps ; l'émetteur est de confiance pour dire *qui*, jamais pour dire *quels droits*. |

Point d'attention : dans le mode tout-en-un, josh écoute sur **toutes** les interfaces du conteneur (`[::]:18000`, mesuré), pas seulement en local. F2 n'est donc une frontière interne que si le réseau du conteneur est fermé (SEC-16).

### 4.2 SaaS multi-tenant (cible, en partie non écrite)

```text
[locataire A] ─┐                       ┌─ josh A (cache A) ─┐
               ├─F1─▶ passerelle ──F6──┤                    ├─F3─▶ GitHub (installations A, B)
[locataire B] ─┘        │              └─ josh B (cache B) ─┘
                        │F7 (secret partagé)
                        ▼
                   web Next.js (Vercel) ──F8──▶ Postgres, Clerk
                        ▲
                        └──F9── GitHub (webhooks, retour d'installation de l'App)
```

| Frontière | Ce qui la traverse | Règle |
|---|---|---|
| F6 entre locataires, dans la passerelle | Caches de règles et de vues, table des annonces, dépôts temporaires, processus josh, jetons GitHub en mémoire | **Toute clé de cache et tout chemin sur disque commencent par l'identifiant du locataire.** Un josh par locataire, jamais partagé. |
| F7 passerelle → web (`/api/internal/repo-token`) | Dépôt demandé, identité ; en retour, demain, un jeton GitHub | La route est sur Internet (Vercel). Le secret partagé seul ne suffit pas (SEC-07). |
| F8 web → Postgres / Clerk | Appartenance à une organisation, association dépôt ↔ installation | La base est la source de vérité de « qui possède quel dépôt ». Une ligne fausse = fuite entre locataires. |
| F9 GitHub → web | Webhooks, paramètre `installation_id` au retour d'installation | **Un `installation_id` reçu en paramètre d'URL n'est jamais une preuve.** Un webhook n'est cru que si sa signature est valide (SEC-09). |

### 4.3 Chaîne de fabrication

```text
PR (fork) ──▶ ci.yml (lecture seule) ──workflow_run──▶ cd-dist.yml (écriture sur main)
                                                          └─artéfact─▶ cd-railway.yml (RAILWAY_TOKEN) ─▶ production
```

Règle : le code d'une PR n'est jamais exécuté par un workflow qui détient un droit d'écriture ou un secret. Elle n'est pas tenue aujourd'hui (SEC-01).

## 5. Surface d'exposition

| Point d'entrée | Authentification | Exposé à | Constats liés |
|---|---|---|---|
| `GET /<dépôt>.git/info/refs?service=git-upload-pack` et `git-receive-pack` | Basic (jeton d'identité en mot de passe) | Internet | SEC-02, 08, 11 |
| `POST /<dépôt>.git/git-upload-pack` | Basic | Internet | SEC-05, 13 |
| `POST /<dépôt>.git/git-receive-pack` | Basic | Internet | SEC-03, 04, 14, 15 |
| `GET /healthz` | Aucune | Internet | — |
| `GET /ready` | Aucune ; déclenche un appel à josh | Internet | SEC-12 |
| `GET /.well-known/oauth-protected-resource` | Aucune ; publie l'émetteur et le client de la CLI | Internet | SEC-26 |
| Tout autre chemin | 404 avant authentification | Internet | SEC-11 |
| josh-proxy, port 18000 | Celle de l'amont, relayée | Réseau du conteneur | SEC-16 |
| `POST /api/internal/repo-token` (web) | Secret partagé en en-tête | Internet | SEC-07 |
| Pages web (`/`, `/git-token`) | Session Clerk, page par page | Internet | SEC-24 |
| `/api/github/webhook` (à écrire) | Signature HMAC | Internet | SEC-09 |
| Retour local de `gfct` (`127.0.0.1:<port aléatoire>`) | `state` aléatoire | Processus et pages web du poste | SEC-27 |
| `~/.config/gitfacet/hosts.json` | Droits du fichier | Comptes locaux du poste | SEC-27 |
| Workflows GitHub Actions | Droits du dépôt GitHub | Contributeurs, forks | SEC-01, 06, 23 |

## 6. Propriétés à tenir

Chaque propriété est testable ; la colonne de droite renvoie au test prévu dans `tests/e2e/run-security.sh` (voir le plan de remédiation).

| N° | Propriété | Test |
|---|---|---|
| P1 | Une identité ne reçoit **aucun objet** (fichier, arbre, commit) hors de sa vue, ni par clone, ni par demande directe d'un identifiant, ni par un push. | T-SHA-*, T-PUSH-01 |
| P2 | Une identité n'apprend **ni le nom ni l'existence** d'un chemin, d'un groupe ou d'un dépôt qu'elle ne voit pas : mêmes codes, mêmes messages. | T-URL-*, T-FUITE-* |
| P3 | Aucune donnée du client n'entre dans l'adresse josh ni dans le filtre. | T-URL-*, T-FILTRE-* |
| P4 | Un jeton n'est accepté que s'il est signé RS256 par une clé de l'émetteur configuré, destiné à cette passerelle, non expiré, et s'il désigne **sans ambiguïté** une personne de l'organisation. | T-JWT-* |
| P5 | Un push ne modifie que ce que l'identité a le droit d'écrire ; les arbres cachés restent identiques à l'octet près. | bancs existants + T-PUSH-* |
| P6 | Aucune requête, même authentifiée, ne peut consommer plus d'une quantité bornée de mémoire, de disque, de temps et de processus. | T-DOS-* |
| P7 | Aucun secret (A3, A4, A6) n'apparaît dans une réponse HTTP, un journal, une ligne de commande ou une couche de l'image. | T-FUITE-* |
| P8 | Le conteneur fonctionne en lecture seule, sans privilège, sous un compte non-root. | T-CONT-* |
| P9 | En mode d'identité `dev`, la passerelle n'est jamais joignable hors de la machine locale. | T-DEV-01 |
| P10 | (SaaS) Aucun état n'est partagé entre deux locataires ; un locataire ne peut pas lier un dépôt ou une installation qu'il n'administre pas. | exigences de conception |
| P11 | Le code d'un contributeur externe n'est jamais exécuté avec un secret ou un droit d'écriture. | contrôle statique des workflows |

## 7. Menaces principales par frontière

| Frontière | Menace | État |
|---|---|---|
| F1 | Injection dans l'adresse josh (double encodage, `..`, retour chariot, `@<sha><filtre>.git`) | **Tenu** : route exacte sur le chemin brut, aucune donnée du client reprise. |
| F1 | Demande d'un objet caché par son identifiant | **Tenu** côté lecture (josh durci, vérifié au démarrage et à chaque annonce). **Non tenu côté push** : SEC-03. |
| F1 | Faux jeton (`alg: none`, HS256, clé inconnue) | **Tenu.** |
| F1 | Jeton valide d'une personne hors organisation | **Non tenu** dans le profil Clerk par défaut : SEC-02. |
| F1 | Jeton volé puis rejoué | Fenêtre de 24 h, jeton non lié à la passerelle : SEC-08. |
| F1 | Épuisement mémoire, connexions lentes, rafale de pushs | **Non tenu** : SEC-04, 05, 15. |
| F2 | Accès direct à josh | Dépend du réseau : SEC-16. |
| F4 | Lien symbolique, sous-module, `.gitmodules` dans un push | **Tenu.** |
| F4 | Objet référencé mais absent du paquet | **Non tenu** : SEC-03. |
| F4 | Nom de chemin que le filtre ne sait pas écrire | Panne durable : SEC-14. |
| F5 | Réponse JWKS géante ou lente, rafale de `kid` inconnus | Délai de 30 s et timeout de 5 s en place ; taille non bornée : SEC-22. |
| F6 | Cache ou dépôt temporaire partagé entre locataires | **Non conçu** : SEC-10. |
| F7 | Secret partagé volé ou deviné | SEC-07. |
| F9 | Liaison d'une installation GitHub appartenant à un autre | **Non conçu** : SEC-09. |
| Fabrication | Code d'un fork exécuté avec écriture sur `main` | **Non tenu** : SEC-01. |
| Fabrication | Action ou outil tiers remplacé en amont | SEC-06. |

## 8. Hypothèses

Si l'une tombe, le modèle est à revoir.

1. **TLS en frontal.** La passerelle écoute en HTTP ; un frontal de confiance (Railway, répartiteur de charge) termine HTTPS. Sans lui, les jetons circulent en clair.
2. **Émetteur honnête.** Le fournisseur d'identité signe des emails réellement vérifiés et protège ses clés.
3. **Amont honnête.** GitHub sert le bon dépôt ; le jeton de service n'a accès qu'au dépôt servi (jeton à portée fine ou jeton d'installation limité à un dépôt).
4. **Hôte honnête.** L'hébergeur et le moteur de conteneurs ne sont pas des attaquants ; les variables d'environnement y sont confidentielles.
5. **Historique linéaire sur `main`.** La coupure dans le temps n'est sûre que sans fusion (mesuré en Phase 0).
6. **`main` seule.** Aucune autre branche ni étiquette n'est servie ni acceptée.
7. **Poste utilisateur mono-utilisateur.** `gfct` protège ses fichiers contre les autres comptes Unix, pas contre un logiciel malveillant lancé par l'utilisateur lui-même.
8. **Dépôt du projet bientôt public.** L'image générique est annoncée comme open source (ticket #12) : les workflows doivent résister à des PR de forks dès maintenant.
9. **Identité mono-domaine.** L'identité est la partie de l'email avant `@` (ADR-006, point 5, encore ouvert). Cette hypothèse est la cause directe de SEC-02 ; elle ne survit pas au multi-tenant.

## 9. Risques acceptés ou hors périmètre

| Sujet | Position |
|---|---|
| Un membre garde ce qu'il a déjà cloné après un retrait de droits | Accepté : inhérent à Git. Seuls les nouveaux contenus sont protégés. |
| Un jeton reste valable jusqu'à son expiration après un départ | Accepté si la durée est courte ; aujourd'hui 24 h, à réduire (SEC-08). |
| Identifiant d'un fichier caché devinable par qui connaît son contenu exact | Accepté en lecture (confirmer un contenu qu'on possède déjà n'apprend rien d'autre) ; **refusé** quand cela permet d'obtenir le fichier (SEC-03). |
| Canaux auxiliaires fins (taille des réponses, temps de calcul d'une vue) | Hors périmètre de la Vague 2 ; à réévaluer pour le SaaS. |
| Compromission de GitHub, de Clerk, de Railway ou de Vercel | Hors périmètre. |
| Défauts internes de josh-proxy | Suivi par veille de versions et analyse d'image (portes CI), pas par audit de son code. |
