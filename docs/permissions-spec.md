# Spécification des permissions — `.permissions` & `.org/`

Toutes les règles d'accès et définitions d'équipes vivent **dans le dépôt GitHub unique** (*Company-as-Code*). Chaque changement de droit est un commit (ou une PR) auditable et réversible par `git revert`.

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

> **Synchronisation externe (optionnelle) :** un job CI peut synchroniser des groupes Google Workspace / Okta en ouvrant un commit ou une PR sur `.org/groups/<nom>.yaml`, sans jamais réintroduire de base externe comme source de vérité.

### `**/.permissions`
Présent dans n'importe quel dossier (et éventuellement à la racine `/`).

```yaml
version: 1
inherit: true              # true par défaut ; false coupe tout héritage du dossier parent
push_mode: direct          # direct (défaut) | pr (interdit git push direct sur main)
history_on_grant: none     # none (défaut : invisible avant T10) | full (greffe historique au partage)
grants:
  "@hr": write
  "@hr-directors": admin
  "bob": read
```

#### Sémantique des 3 rôles (inspirée Google Drive / Notion, sans le partage incontrôlé)

| Rôle | Lire (`pull`) | Modifier fichiers (`push`) | Créer sous-dossiers | Modifier `.permissions` (partager / révoquer) |
|---|---|---|---|---|
| **`read`** | Oui | Non (`403`) | Non (`403`) | Non (`403`) |
| **`write`** | Oui | Oui | Oui *(hérite du parent)* | **Non (`403`)** |
| **`admin`** | Oui | Oui | Oui | **Oui** |

- **Résolution multi-règles :** si un utilisateur matche plusieurs entrées dans les règles actives d'un dossier (ex. via `@all: read` et `@ops: write`), le rôle effectif est le **maximum** (`admin > write > read`), sauf règle explicite `deny` si ajoutée ultérieurement.
- **Coupure d'héritage (`inherit: false`) :** remet les droits hérités à zéro à ce nœud (seuls les `grants` locaux et les super-admins `.org/admins.yaml` s'appliquent). Les utilisateurs hors `grants` locaux ne voient **ni le sous-dossier, ni son `.permissions`, ni même son nom**.

---

## 3. Règles d'héritage et arbres imbriqués

```mermaid
flowchart TD
  ROOT["/ (.permissions)<br/>@all: read · admins: admin"]
  SKILLS["skills/ (.permissions)<br/>inherit: true · push_mode: pr<br/>@all: write · @tech: admin"]
  HR["hr/ (.permissions)<br/>inherit: false<br/>@hr: write · @hr-directors: admin"]
  HRPUB["hr/onboarding/<br/>(pas de .permissions)<br/>→ hérite de hr/"]
  HRPRIV["hr/private/ (.permissions)<br/>inherit: false<br/>@hr-directors: admin"]

  ROOT --> SKILLS
  ROOT --> HR
  HR --> HRPUB
  HR --> HRPRIV

  style HRPRIV fill:#3b1d2a,stroke:#f87171,color:#fff
  style HR fill:#2a2518,stroke:#fbbf24,color:#fff
  style SKILLS fill:#172b28,stroke:#34d399,color:#fff
```

Dans cet arbre :
- Un membre de `@ops` voit `skills/`, ne voit **rien** sous `hr/`.
- Un membre de `@hr` (non directeur) voit `skills/`, `hr/` et `hr/onboarding/`, mais **ne voit même pas l'existence** de `hr/private/`.
- Un membre de `@hr-directors` voit tout sous `hr/` et peut partager/révoquer via `.permissions`.

---

## 4. Garde-fous `pre-receive` obligatoires côté proxy

Chaque `git push` passe par ces 6 contrôles atomiques **avant** tout `unapply` ou push vers GitHub :

1. **Vérification de rôle par chemin :**
   - Fichier ordinaire modifié/créé/supprimé → l'utilisateur doit avoir `write` ou `admin` sur son dossier au commit de base.
   - Fichier `.permissions` modifié/créé/supprimé → l'utilisateur doit avoir **`admin`** sur ce dossier (ou sur le dossier parent lors de la création d'un nouveau sous-dossier).
   - Fichier `.org/groups/<g>.yaml` → l'utilisateur doit être dans `owners` de `<g>` ou dans `.org/admins.yaml`.
   - Fichier `.org/admins.yaml` → uniquement un membre actuel de `.org/admins.yaml`.
2. **Protection anti-effacement de sous-dossier caché (`inherit: false`) :**
   - Si un utilisateur tente de supprimer ou renommer un dossier `D` (ex. `hr/`) qui contient dans le repo maître un sous-dossier `D/private/` invisible pour lui → **rejet `403`**.
   - Modifier `hr/.permissions` ne lève **jamais** le verrou `inherit: false` de `hr/private/.permissions`.
3. **Interdiction de `push` direct si `push_mode: pr` :**
   - Si la cible est `refs/heads/main` (ou la branche par défaut) et qu'au moins un chemin touché est sous `push_mode: pr` → rejet avec consigne explicite (`git push origin <branche>` pour ouvrir une PR).
4. **Validation syntaxique YAML :**
   - Tout `.permissions` ou `.org/groups/*.yaml` invalide (YAML cassé, rôle inconnu, groupe inexistant, auto-lockout supprimant le dernier admin de `.org/admins.yaml`) est rejeté avant d'entrer dans `main`.
5. **Frontière de confidentialité des messages de commit :**
   - Si un commit unique touche simultanément deux zones ayant des ensembles de lecteurs différents (ex. `skills/` + `hr/private/`), le proxy rejette par défaut (ou exige un flag explicite) afin qu'un message de commit sensible ne fuite jamais vers la zone la plus large.
6. **Évaluation en lecture seule de la vue (`josh-core`) :**
   - Un utilisateur ne peut jamais choisir son filtre URL : le proxy injecte le filtre compilé à partir de son identité authentifiée.

---

## 5. Auditabilité (« zéro mystère Notion »)

Parce que toutes les règles sont dans Git, le proxy expose une commande/API `explain(user, path)` déterministe :

```text
$ git-acl explain carole hr/private/salaires.md
ALLOW (admin)
  ├─ Règle : hr/private/.permissions:6  →  "@hr-directors": admin  (inherit: false)
  ├─ Groupe : .org/groups/hr-directors.yaml:4  →  carole ∈ members
  ├─ Dernier octroi continu (birth_commit) : M3 (2026-12-02, par antoine, "feat: Carole directrice RH")
  └─ Historique visible : depuis M3 (history_on_grant: none)
```

---

## 6. Compilation vers `josh-core`

À chaque mise à jour de `HEAD` (uniquement si un epoch `.permissions` / `.org/` a changé) :

1. Résoudre pour l'utilisateur `u` l'ensemble des préfixes visibles à `HEAD` et leurs exclusions (`inherit: false` inaccessibles).
2. Pour chaque préfixe visible `P`, parcourir les epochs en arrière depuis `HEAD` pour obtenir `birth_commit(u, P)` et `prev = parent(birth_commit)`.
3. Émettre le filtre natif Josh :
   - Si `history_on_grant: none` et `birth_commit` postérieur à la racine : `:rev(<=prev:empty)[::P/]`
   - Si sous-dossier enfant caché `P/private/` : `:exclude[::P/private/]`
   - Envelopper dans `:~(history="no-splice")[ ... ]` (pour les chemins en `none`).

> **Note sur les droits `read` :** un chemin en `read` est inclus dans le filtre de lecture `josh-core`, et bloqué en écriture par le contrôle #1 du `pre-receive` au `git push`.
