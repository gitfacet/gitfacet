> **Document archivé le 9 décembre 2026 — ne fait plus foi.** Format v2 avec `files:`, `push_mode`, `history_on_grant` et `owners` : **n'est plus le format accepté au push**. Référence : [`openspec/specs/format-permissions/spec.md`](../../openspec/specs/format-permissions/spec.md) et [`openspec/specs/resolution-droits/spec.md`](../../openspec/specs/resolution-droits/spec.md) ; décision : [ADR-001](../adr/ADR-001-modele-acl.md). La passerelle lit encore ce format pour le dépôt de démonstration `etdej/git-acl-demo` (compatibilité en lecture). Les garde-fous du §4 issus du banc `tests/phase0/` sont repris dans [`openspec/specs/controle-push/spec.md`](../../openspec/specs/controle-push/spec.md). Index : [`docs/archive/README.md`](README.md).

# Spécification des permissions — `.permissions` & `.org/`

Toutes les règles d'accès et définitions d'équipes vivent **dans le dépôt GitHub unique** (*Company-as-Code*). Chaque changement de droit est un commit auditable et réversible par `git revert`.

---

## 1. Structure dans le dépôt

```text
.org/
  admins.yaml              # Super-admins globaux (ex. cofondateurs)
  groups/
    all.yaml               # Tous les employés
    ops.yaml               # Équipe Ops
    hr.yaml                # Équipe RH
    hr-directors.yaml      # Direction RH
skills/
  .permissions             # Droits + push_mode sur les skills partagés
  ...
hr/
  .permissions             # Droits équipe RH
  policies/
  private/
    .permissions           # inherit: false → coupe l'héritage de hr/
    salaires.md
users/
  alice/
    .permissions           # Espace privé d'Alice (inherit: false)
```

---

## 2. Syntaxe des fichiers

### `.org/admins.yaml`
Seuls les membres listés ici peuvent éditer `.org/admins.yaml` et créer/supprimer des fichiers dans `.org/groups/`.

```yaml
version: 1
push_mode: pr              # Recommandé : toute modif des super-admins passe par PR
admins:
  - antoine
  - etienne
```

### `.org/groups/<nom>.yaml`
Un fichier par groupe évite les conflits d'édition et permet de déléguer la gestion de chaque équipe sans donner les droits globaux.

```yaml
version: 1
owners:                    # Peuvent ajouter/retirer des membres (en plus de .org/admins.yaml)
  - carole
members:
  - carole
  - claire
  - julien
```

> **Synchronisation externe (optionnelle) :** un job CI peut synchroniser des groupes Google Workspace / Okta en poussant un commit sur `.org/groups/<nom>.yaml`, sans jamais réintroduire de base externe comme source de vérité.

### `**/.permissions` — format v2 (dossier + surcharges par fichier)

Un fichier `.permissions` peut être présent à la racine de **n'importe quel dossier** (y compris `/`). Il a deux portées, comme une page Notion et ses sous-pages :

1. **La portée dossier** (clés de premier niveau) : s'applique au dossier, à tous ses fichiers et à tous ses sous-dossiers qui n'ont pas leur propre `.permissions`.
2. **La portée fichier** (clé `files:`) : des surcharges pour des **fichiers enfants directs** de ce dossier, nommés un par un.

```yaml
version: 2                 # 2 obligatoire dès qu'une clé `files:` est présente

# ── Portée dossier ─────────────────────────────────────────────
inherit: true              # true (défaut) | false : coupe l'héritage du dossier parent
push_mode: direct          # direct (défaut) | pr : interdit le push direct sur main
history_on_grant: none     # none (défaut) | full : greffe l'historique au moment du partage
grants:
  "@all": read
  "@rh": write
  "@rh-directors": admin

# ── Portée fichier (enfants directs uniquement) ────────────────
files:
  "grille-salaires.md":    # restreint : seuls les directeurs RH le voient
    inherit: false
    grants:
      "@rh-directors": admin
  "politique-rh.md":       # élargi : les managers peuvent aussi l'éditer, via PR
    push_mode: pr
    grants:
      "@managers": write
```

> **Format v2 ≠ Phase 2 produit.** `version: 2` est la version du **format de fichier**. Pour le calendrier produit (`docs/roadmap.md`) : en Phase 1, `push_mode` est validé et stocké, mais toutes les écritures restent directes sur `main` (`docs/protocol.md`). Le garde-fou n° 3 (`pr`) ne s'applique qu'à partir de la Phase 2 (Change Requests).

#### Clés de premier niveau

| Clé | Type | Défaut | Rôle |
|---|---|---|---|
| `version` | `1` \| `2` | — (obligatoire) | `1` : sans `files:`. `2` : autorise `files:`. Un proxy refuse toute clé inconnue, pour qu'une ancienne version ne puisse pas ignorer une restriction en silence. |
| `inherit` | booléen | `true` | `false` remet à zéro les droits hérités des dossiers parents. |
| `push_mode` | `direct` \| `pr` | hérité du parent le plus proche, sinon `direct` | `pr` : tout changement sur `main` doit passer par une PR. |
| `history_on_grant` | `none` \| `full` | hérité du parent le plus proche, sinon `none` | Historique visible avant le partage (voir `architecture.md` §4). |
| `grants` | map `principal → rôle` | `{}` | Principal = `login` ou `@groupe` (`.org/groups/<groupe>.yaml`). Rôle = `read` \| `write` \| `admin`. |
| `files` | map `nom de fichier → entrée` | `{}` | Surcharges par fichier (v2 uniquement). |

#### Entrée `files.<nom>`

| Clé | Défaut | Effet |
|---|---|---|
| `inherit` | `true` | `true` : **élargit** seulement. Les droits du dossier s'appliquent, et `grants` s'y ajoute (rôle max). `false` : **remplace**. Seuls les `grants` du fichier et les super-admins s'appliquent, ce qui permet de **restreindre**. |
| `grants` | `{}` | Même syntaxe que pour le dossier. |
| `push_mode` | celui du dossier | Ex. une politique publiée en `pr` dans un dossier en `direct`. |
| `history_on_grant` | celui du dossier | Idem. |

**Règles sur la clé `<nom>` :**
- Nom exact d'un **fichier enfant direct** du dossier. Pas de `/`, pas de glob, pas de dossier (un sous-dossier a son propre `.permissions`), pas `.permissions` lui-même, ni `.` ou `..`.
- L'entrée doit désigner un fichier **existant** dans le commit poussé. Une entrée orpheline est rejetée (voir garde-fou n° 7).

#### Sémantique des 3 rôles (inspirée Google Drive / Notion, sans le partage incontrôlé)

| Rôle | Lire (`pull`) | Modifier (`push`) | Créer dans le dossier | Changer le partage |
|---|---|---|---|---|
| **`read`** | Oui | Non (`403`) | Non (`403`) | Non (`403`) |
| **`write`** | Oui | Oui | Oui *(rôle sur le dossier)* | **Non (`403`)** |
| **`admin`** | Oui | Oui | Oui | **Oui** : `admin` du dossier pour tout le `.permissions`, `admin` d'un fichier pour sa seule entrée `files.<nom>` |

- **Plusieurs règles à un même niveau :** si un utilisateur matche plusieurs entrées (ex. `@all: read` et `@rh: write`), il obtient le **maximum** (`admin > write > read`).
- **Pas de `deny` en v2 :** on ne retire un droit hérité qu'avec `inherit: false`, en relistant qui garde l'accès. C'est plus verbeux mais toujours lisible : la liste complète des personnes qui ont accès est écrite à un seul endroit.
- **Visibilité :** un dossier ou un fichier sans droit `read` n'existe pas dans la vue de l'utilisateur. Il est absent de l'arbre, de l'historique et de `git log`.

> ⚠️ **Le nom d'un fichier restreint reste visible.** `.permissions` suit toujours la **portée dossier** : tout lecteur du dossier lit ce fichier, donc les clés de `files:` (ex. `grille-salaires.md`) et la liste de qui y a accès. Pour cacher jusqu'au **nom**, mettez le fichier dans un sous-dossier en `inherit: false` (son `.permissions` est alors lui aussi invisible).

#### Algorithme de résolution (déterministe)

```text
role(u, chemin):
  si u ∈ .org/admins.yaml            → admin
  r ← aucun
  pour chaque dossier D de "/" jusqu'au dossier de `chemin` (inclus) :
      P ← D/.permissions             (absent → on passe)
      si P.inherit = false           → r ← aucun
      r ← max(r, match(P.grants, u))
  si `chemin` est un fichier F et que P_parent.files[F] existe :
      E ← P_parent.files[F]
      si E.inherit = false           → r ← aucun
      r ← max(r, match(E.grants, u))
  retourner r

match(grants, u) = max des rôles des entrées `u` et `@g` avec u ∈ members(g)

push_mode(chemin), history_on_grant(chemin) =
  valeur de files[F] si définie, sinon celle du .permissions le plus proche qui la définit, sinon le défaut
```

Le niveau le plus profond n'« écrase » jamais vers le bas, sauf avec `inherit: false`. Ainsi, un `read` posé sur un fichier ne retire pas le `write` hérité du dossier.

#### Cas élargi : partager un fichier sans son dossier

```yaml
# rh/.permissions
version: 2
grants:
  "@rh": write
files:
  "charte-teletravail.md":
    grants:
      "@all": read
```

Un employé hors `@rh` voit `rh/` avec **un seul fichier** : `charte-teletravail.md`. Il ne voit ni les autres fichiers de `rh/`, ni `rh/.permissions`. Comme dans Notion, une page partagée apparaît à son emplacement, sans le reste de l'espace.

## 3. Règles d'héritage et arbres imbriqués

```mermaid
flowchart TD
  ROOT["/ (.permissions)<br/>@all: read · etienne: admin"]
  SKILL["company-brain/ (.permissions)<br/>push_mode: pr<br/>@dev: write"]
  DEV["dev/ (.permissions)<br/>@dev: write · alice: admin"]
  DEVADR["dev/choix-tech.md<br/>(files:) push_mode: pr"]
  RH["rh/ (.permissions)<br/>inherit: true<br/>@all: read · @rh: write · @rh-directors: admin"]
  RHPOL["rh/politique-rh.md<br/>(files:) push_mode: pr<br/>+ @managers: write"]
  RHSAL["rh/grille-salaires.md<br/>(files:) inherit: false<br/>@rh-directors: admin"]

  ROOT --> SKILL
  ROOT --> DEV
  ROOT --> RH
  DEV --> DEVADR
  RH --> RHPOL
  RH --> RHSAL

  style RHSAL fill:#3b1d2a,stroke:#f87171,color:#fff
  style RH fill:#2a2518,stroke:#fbbf24,color:#fff
  style SKILL fill:#172b28,stroke:#34d399,color:#fff
```

Dans cet arbre (jeu de données de référence `brain/` *(lien retiré : cible supprimée)*) :
- Un membre de `@dev` (ex. `bob`) lit tout le dépôt sauf `rh/grille-salaires.md`, et écrit dans `company-brain/` et `dev/`.
- Un membre de `@rh` non directeur (ex. `claire`) écrit dans `rh/`, mais ne voit pas `rh/grille-salaires.md` (seul son nom reste visible dans `rh/.permissions`).
- Un membre de `@rh-directors` (`carole`) voit tout sous `rh/` et peut partager/révoquer via `rh/.permissions`.

---

## 4. Garde-fous obligatoires côté proxy

Chaque `git push` passe par ces contrôles atomiques **avant** tout `unapply` ou push vers GitHub. josh-proxy n'offre pas ce contrôle : un push vers un chemin hors de la vue n'est pas refusé mais **ignoré en silence** (le client voit un push réussi et son clone diverge ; banc `tests/phase0/`, scénario 05). La passerelle doit donc recevoir le push elle-même, appliquer ces contrôles, puis le transmettre à josh ; ce montage reste à construire. Les rôles sont toujours calculés sur le **commit de base**, avant le changement : on ne peut pas s'accorder un droit et l'utiliser dans le même push.

1. **Vérification de rôle par chemin :**
   - Fichier ordinaire modifié ou supprimé → rôle `write` ou `admin` sur **ce fichier** (rôle effectif, surcharges `files:` comprises).
   - Fichier ordinaire créé → `write` sur son dossier.
   - `.permissions` modifié → le proxy calcule un **diff sémantique YAML** :
     - changement d'une clé de premier niveau (`inherit`, `grants`, `push_mode`, `history_on_grant`, `version`) → `admin` sur le dossier ;
     - ajout, modification ou suppression de `files.<nom>` uniquement → `admin` sur le fichier `<nom>` ;
     - création ou suppression du fichier `.permissions` → `admin` sur le dossier (ou sur le parent lors de la création d'un nouveau sous-dossier).
   - `.org/groups/<g>.yaml` → l'utilisateur doit être dans `owners` de `<g>` ou dans `.org/admins.yaml`.
   - `.org/admins.yaml` → uniquement un membre actuel de `.org/admins.yaml`.
2. **Protection anti-effacement de contenu caché :**
   - Supprimer ou renommer un dossier `D` qui contient, dans le repo maître, un sous-dossier **ou un fichier** invisible pour l'utilisateur → **rejet `403`**.
   - Modifier `hr/.permissions` ne lève **jamais** le verrou `inherit: false` de `hr/private/.permissions`. De même, modifier les clés de premier niveau ne touche jamais une entrée `files.<nom>` en `inherit: false`.
3. **Interdiction de `push` direct si `push_mode: pr` :**
   - Si la cible est `refs/heads/main` (ou la branche par défaut) et qu'au moins un chemin touché est en `push_mode: pr` (dossier ou fichier) → rejet avec consigne explicite (`git push origin <branche>` pour ouvrir une PR).
4. **Validation syntaxique et sémantique du YAML :**
   - Rejet de tout `.permissions` ou `.org/groups/*.yaml` invalide : YAML cassé, clé inconnue, rôle inconnu, groupe inexistant, `files:` avec `version: 1`, clé `files` contenant `/`, un glob, un dossier, `.permissions`, `.` ou `..`.
   - Rejet d'une auto-exclusion : suppression du dernier admin de `.org/admins.yaml`, ou entrée `files.<nom>` en `inherit: false` sans aucun `admin` (hors super-admins).
5. **Frontière de confidentialité des messages de commit :**
   - Si un commit touche des chemins dont les **ensembles de lecteurs diffèrent**, le proxy rejette par défaut (ou exige un flag explicite), pour qu'un message de commit sensible ne fuite jamais vers la zone la plus large. Raison : josh montre un commit mixte dans la vue de quiconque voit une partie de ses chemins, avec son message, son auteur et sa date complets (scénario 03). Exemples : `skills/` + `hr/private/`, ou `rh/politique-rh.md` + `rh/grille-salaires.md`. La règle s'applique au niveau fichier.
6. **Évaluation en lecture seule de la vue (`josh-core`) :**
   - Un utilisateur ne peut jamais choisir son filtre URL : le proxy injecte le filtre compilé à partir de son identité authentifiée. josh ne doit donc jamais être joignable directement, puisque le filtre se choisit dans l'URL (scénario 10).
   - Le filtre `:pin` n'est jamais émis : il renvoie le dépôt complet, non filtré (scénario 06).
7. **Pas d'entrée `files:` orpheline :**
   - Dans le commit poussé, chaque clé `files.<nom>` doit désigner un fichier existant.
   - Conséquence voulue : **renommer, déplacer ou supprimer un fichier qui a une entrée explicite oblige à modifier `.permissions` dans le même push**, donc à être `admin` de ce fichier (contrôle n° 1). Un renommage ne peut pas faire perdre une restriction en silence.
8. **Pas de demande d'objet par identifiant :**
   - josh-proxy tel que livré force trois réglages git (`uploadpack.allowAnySHA1InWant`, `uploadpack.allowReachableSHA1InWant`, `uploadpack.allowTipSHA1InWant`) qui autorisent un client à demander n'importe quel objet par son identifiant, même absent de sa vue. Un identifiant de fichier ne dépend que de son contenu : quiconque y a eu accès un jour le connaît.
   - Les trois réglages sont remis à faux par les variables d'environnement `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_n` et `GIT_CONFIG_VALUE_n` du conteneur josh. Vérifié par le scénario 12 : l'objet caché est alors refusé. Le push fonctionne toujours avec ces réglages (tous les scénarios tournent sur ce josh durci, dont les pushs des scénarios 04 et 07).
9. **Ne servir que `main`, épinglée sur le commit du calcul :**
   - josh annonce et sert à travers une vue **toutes** les branches et étiquettes du dépôt, et une branche créée avant un octroi puis jamais fusionnée échappe à la coupure dans le temps : son contenu antérieur et caché fuit (scénario 16). Aucune option de josh ne l'empêche.
   - Le proxy demande donc à josh la vue du commit de tête qui a servi au calcul des droits, par l'adresse `…/depot.git@<identifiant de 40 caractères><filtre>.git`, qui n'annonce que ce commit (scénario 18), et n'annonce lui-même que `HEAD` et `refs/heads/main`.
   - Un push vers une autre référence que `refs/heads/main` est refusé par le proxy : josh l'accepterait, même par l'adresse `…@refs/heads/main…`, qui limite seulement la lecture (scénario 16). Le push est transmis à josh par la même adresse épinglée, que josh refuse si `main` a bougé depuis le calcul (scénario 18).
10. **Ne jamais transmettre les options de push (`git push -o …`) :**
    - josh annonce à tout client qu'il accepte des options de push et en exécute certaines : `-o force` force l'écriture dans GitHub et efface des commits cachés, ou tout l'historique avec un commit sans parent (scénario 18) ; `-o base=main` crée une branche (scénario 16).
    - Le proxy n'annonce pas cette possibilité et refuse tout push qui porte des options.
11. **Exclusions sans barre finale, et refus d'un fichier au nom d'un chemin caché :**
    - Avec une exclusion écrite avec barre finale (`:exclude[::rh/direction/]`), un fichier poussé nommé `rh/direction` est accepté par josh et **remplace le dossier caché** dans GitHub. Écrite sans barre finale (`:exclude[::rh/direction]`), la même exclusion donne la même vue et ce push est ignoré (scénario 17). Une exclusion s'écrit donc toujours sans barre finale.
    - En plus, le proxy refuse tout chemin poussé qui est, contient ou est contenu dans un chemin que la personne ne peut pas lire, ou qui n'en diffère que par la casse. Les liens symboliques (transmis tels quels par josh) et les sous-modules (ignorés en silence) sont refusés.
12. **Entretien du dépôt interne de josh :**
    - Chaque clone ajoute un fichier de paquet (fichier où Git range ses objets compressés) dans le dépôt interne de josh, chaque push deux. Au-delà de 32, tout push échoue, **mais le push déclaré en échec est quand même écrit dans GitHub** (scénario 19). L'option `--gc` de josh ne regroupe que toutes les 60 minutes.
    - Le proxy regroupe ces fichiers à chaud avant la limite, avec la commande vérifiée de `tests/phase0/README.md`, et ne lance jamais `git repack -a -d` sans `--cruft`, qui corrompt ce dépôt. Il détermine le résultat d'un push en relisant la tête de `main` sur GitHub, pas d'après le seul code de retour de josh.

---

## 5. Auditabilité (« zéro mystère Notion »)

Parce que toutes les règles sont dans Git, le proxy expose une commande/API `explain(user, path)` déterministe, qui suit l'algorithme de résolution pas à pas :

```text
$ git-acl explain carole hr/private/salaires.md
ALLOW (admin)
  ├─ Règle : hr/private/.permissions:6  →  "@hr-directors": admin  (inherit: false)
  ├─ Groupe : .org/groups/hr-directors.yaml:4  →  carole ∈ members
  ├─ Dernier octroi continu (birth_commit) : 9f3c2a1 (2026-12-02, par antoine, "feat: Carole directrice RH")
  └─ Historique visible : depuis 9f3c2a1 (history_on_grant: none)

$ git-acl explain claire rh/grille-salaires.md
DENY (aucun rôle)
  ├─ rh/.permissions:5           →  "@rh": write             (portée dossier)
  ├─ rh/.permissions:11          →  files["grille-salaires.md"].inherit: false  → remise à zéro
  └─ rh/.permissions:12-13       →  claire ∉ { @rh-directors }
```

---

## 6. Compilation vers `josh-core`

À chaque mise à jour de `HEAD` (uniquement si un epoch `.permissions` / `.org/` a changé) :

1. Résoudre pour l'utilisateur `u` l'ensemble des **chemins visibles** à `HEAD` (préfixes de dossiers et fichiers isolés), avec leurs exclusions.
2. Pour chaque chemin visible `P`, parcourir les epochs en arrière depuis `HEAD` pour obtenir `birth_commit(u, P)`. Les entrées `files:` vivent dans `.permissions` : l'index des epochs ne change pas.
3. Émettre le filtre natif Josh :
   - Dossier visible : `::P/`. Fichier partagé seul (dossier invisible) : `::P` (sélection d'un fichier).
   - Plusieurs chemins : `:[::a/,::b/]`.
   - Sous-dossier caché `P/private/` : `:[…]:exclude[::P/private]` (sans barre finale, voir §4, garde-fou n° 11). Fichier caché `P/f.md` : `:exclude[::P/f.md]`. Le `.permissions` d'un dossier invisible est exclu avec lui.
   - Si `history_on_grant: none` et `birth_commit` postérieur à la racine : un seul `:rev` au premier niveau, avec une période par octroi, chacune portant le filtre **complet** de la période, le tout enveloppé dans `no-splice`. Pour un droit sur `rh/` accordé au commit `G` à un utilisateur qui voyait déjà `company-brain/` :
     `:~(history="no-splice")[:rev(<G:[::company-brain/],_:[::company-brain/,::rh/])]`
     Deux octrois successifs : `:rev(<G1:[F0],<G2:[F1],_:[F2])`. `G` est l'identifiant complet de 40 caractères ; la première règle qui correspond l'emporte et `_` vaut pour tous les autres commits. `:rev` placé dans une composition `:[...]` donne un dépôt vide ; sans `no-splice`, josh greffe l'historique antérieur du chemin et le fait fuir (scénarios 06 et 07).
   - Limite : la coupure n'est sûre que sur un historique linéaire. Une branche commencée avant `G` et fusionnée après fait apparaître son contenu antérieur (scénario 06) ; non fusionnée, elle y échappe aussi (scénario 16), d'où `main` seule servie (§4, garde-fou n° 9).

> **Note sur les droits `read` :** un chemin en `read` est inclus dans le filtre de lecture `josh-core`, et bloqué en écriture par le contrôle n° 1 du §4 au `git push`.

---

## 7. Schéma de validation

Le format est décrit en JSON Schema dans [`permissions.schema.json`](permissions-v2.schema.json). Les éditeurs (VS Code + extension YAML) et la CI peuvent valider chaque `.permissions` avant le push. Le proxy reste l'autorité finale : il ajoute les contrôles que le schéma ne peut pas exprimer (groupes existants, fichiers existants, rôles au commit de base).
