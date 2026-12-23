# E2E Scenario Specification — `core` Module (`git-acl` Server)

This document specifies **one by one** all end-to-end scenarios that the server module (`server/` with native `FacetEngine` materialization) must validate in CI, from simplest to most complex, so they can be reviewed, agreed on, and automated.

---

## 1. Architecture of the E2E Harness (`core`)

The harness tests the full server as a **Git black box** with zero external dependencies (**no OIDC** and **no GitHub**):

```text
┌───────────────────────────┐
│   git client (scenario)   │  Authorization: Basic <user>:<user>
└─────────────┬─────────────┘
              │ HTTP Git Smart Protocol
              ▼
┌───────────────────────────┐
│ Auth + gateway (`server/`)│  IDENTITY_PROVIDER=dev
│ Native FacetEngine         │  materialized facets and ReaderGuard
└─────────────┬─────────────┘
              │ HTTP + local service token
              ▼
┌───────────────────────────┐
│ Upstream Git (container)  │  lighttpd + git http-backend
└───────────────────────────┘
```

> **Environment separation:**
> - **CI E2E harness (`core`):** `IDENTITY_PROVIDER=dev` (user passed directly by the test, zero OIDC) + local Git repository in a container.
> - **Railway deployment:** same generic Docker image (distributed privately), launched with `IDENTITY_PROVIDER=oidc` and the real OIDC app (`OIDC_ISSUER`, `OIDC_AUDIENCES`, `OIDC_CLI_CLIENT_ID`, etc.) in front of the real upstream repository.

### Dual Oracle on Every Scenario

Every scenario checks **both sides**:

1. **Client side (`git`)**:
   - Exit code (`0` when accepted, non-zero when denied).
   - On refusal: HTTP status (`401` / `403` / `404` / `503`) or `remote: git-acl: denied: <path>: <code>: <explanation>` line; **no leak** of hidden path, file, directory, or group names.
   - After `clone`/`fetch`: exact list of present/absent files + check that `git rev-list --all --objects` and `git log --all` contain no forbidden object, name, or content.
   - After an accepted update, fetch the targeted branch and check for divergence from the pushed tip.
2. **Local upstream repository side (`upstream`)**:
   - On refusal: `HEAD` strictly unchanged, 0 commits added, 0 branches created.
   - On acceptance, only the targeted ref changes. Verify its exact parent, linear replay, file contents and untouched hidden trees.
   - In **all** cases: the `tree` hashes (`git rev-parse main:<dir>`) of all hidden or unaffected directories remain **strictly unchanged**.

---

## 2. Reference Dataset

All scenarios start from this single initial repository, cleanly reset between scenarios that write.

### 2.1 Users and Groups

**Repository admins (granted `admin` in the root `/.permissions`, [ADR-019](../../docs/adr/ADR-019-repository-admins-from-root-permissions.md)):** `antoine`, `etienne`. They have no override: like everyone, they see nothing inside a folder with `inherit: false` that doesn't grant them, and only they may change `.org/`. `admin: true` in the directory is ignored and no longer appears in the dataset. Every name below is declared in `.org/identities.yaml` (`sub: user_<name>`, as issued by the test IdP); `zoe` is not.

**`@all` (built-in):** automatically matches **any authenticated user** (no `.org/groups/all.yaml` file; that filename is reserved and rejected).

**Groups (`.org/groups/<name>.yaml`):**

| Group | Members |
|---|---|
| `@dev` | `alice`, `bob`, `prestataire` |
| `@rh` | `carole`, `claire` |
| `@rh-directors` | `carole` |
| `@managers` | `alice`, `julien` |

**Tested user profiles:**

| User | Repository admin | Groups | Profile / test purpose |
|---|---|---|---|
| `antoine` | **Yes** | *(none needed)* | Repository admin, listed only in the root `.permissions`: `admin` everywhere except closed folders, where he gets nothing |
| `etienne` | **Yes** | *(none needed)* | Repository admin, also the local `admin` of `juridique/` (closed folders need an admin of their own) |
| `alice` | No | `@dev`, `@managers` | Multi-group + local `admin` (`dev/`, `users/alice/`) |
| `bob` | No | `@dev` | Group `write` + personal `admin` (`users/bob/`) + deeper `read` on `dev/archives/` |
| `carole` | No | `@rh`, `@rh-directors` | `admin` on `rh/` and restricted HR directories (`rh/direction/`, `rh/archives/confidentiel/`) |
| `claire` | No | `@rh` | **`write` on a parent (`rh/`, `rh/archives/`) that contains hidden subdirectories** (critical collision & deletion scenarios) |
| `julien` | No | `@managers` | `read` via `@all` + access to reopened subdirectory `rh/direction/annonce-publique/` and `juridique/`, 0 write access |
| `zoe` | No | **No group** | Authenticated user with no group: verifies built-in `@all` grants `read` wherever `@all` applies, 0 write access |
| `prestataire` | No | `@dev` | Used on the **no-`@all` variant** (`L08`, `A05`): access limited to `company-brain/` and `dev/` |
| `fantome` | No | **No group** | Used on the **no-`@all` variant** (`L03`): authenticated but no access -> empty view (`403`) |

### 2.2 Directory Tree and `.permissions` Rules (Directory Granularity Only)

Every folder `.permissions` below the root writes `inherit` out, and every `inherit: false` file grants `admin` to someone in that file, as a push through the gateway requires (ADR-019); only the root file omits `inherit`.

| Path | `inherit` | `grants` | Initial files | Role in matrix |
|---|---|---|---|---|
| `/` (`.permissions`) | *(absent, root)* | `@all: read`, `antoine: admin`, `etienne: admin` | `README.md` | Root readable by any authenticated user (`@all`); its `admin` grants make `antoine` and `etienne` the repository admins |
| `.org/` | *(fixed rule)* | *(outside `.permissions`)* | `users.yaml`, `groups/*.yaml` | Readable if user has access to `/` (or repo), writable by repository admins only |
| `company-brain/` | `true` | `@dev: write` | `SKILL.md` | Inherits `@all: read`, adds `@dev: write` |
| `dev/` | `true` | `@dev: write`, `alice: admin` | `choix-tech.md`, `notes.md` | Team folder with local `admin` + group `write` |
| `dev/sous-dossier/` | *(absent)* | *(inherits from `dev/`)* | `guide.md` | Plain inheritance without `.permissions` |
| `dev/archives/` | `true` | `bob: read` | `2025.md` | Verifies a deeper `read` **does not downgrade** inherited `write` (`max`) |
| `rh/` | `true` | `@all: read`, `@rh: write`, `@rh-directors: admin` | `politique-rh.md`, `note-interne.md` | Multiple rules combined at the same level (`max`) |
| `rh/direction/` | **`false`** | `@rh-directors: admin` | `grille-salaires.md` | **Inheritance cutoff**: hidden from `claire` even though she has `write` on `rh/` |
| `rh/direction/annonce-publique/` | **`false`** | `@managers: read`, `@rh-directors: admin` | `communique.md` | **Nested re-inclusion**: visible to `@managers` inside a hidden parent directory |
| `rh/archives/` | *(absent)* | *(inherits from `rh/`)* | `2025.md` | Directory writable by `claire` containing a hidden subdirectory |
| `rh/archives/confidentiel/` | **`false`** | `@rh-directors: admin` | `audit.md` | Hidden subdirectory inside `rh/archives/` |
| `users/alice/` | **`false`** | `alice: admin` | `notes.md` | `alice`'s private personal space |
| `users/bob/` | **`false`** | `bob: admin` | `notes.md` | `bob`'s private personal space |
| `juridique/` | **`false`** | `@managers: read`, `etienne: admin` | `statuts.md` | Closed directory managed by its local admin `etienne`; the other repository admin, `antoine`, gets nothing there (`A08`) |

### 2.3 Effective Roles Matrix (`User x Path`, Main Dataset)

Legend: `-` = `none` (invisible), `R` = `read`, `W` = `write`, `A` = `admin`.

| User | `/` | `.org/` | `company-brain/` | `dev/` & `dev/sous-dossier/` | `dev/archives/` | `rh/` & `rh/archives/` | `rh/direction/` | `rh/direction/annonce-publique/` | `rh/archives/confidentiel/` | `users/alice/` | `users/bob/` | `juridique/` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `antoine` | **A** | **A** | **A** | **A** | **A** | **A** | - | - | - | - | - | - |
| `etienne` | **A** | **A** | **A** | **A** | **A** | **A** | - | - | - | - | - | **A** |
| `alice` | R | R | **W** | **A** | **A** | R | - | R | - | **A** | - | R |
| `bob` | R | R | **W** | **W** | **W** | R | - | - | - | - | **A** | - |
| `carole` | R | R | R | R | R | **A** | **A** | **A** | **A** | - | - | - |
| `claire` | R | R | R | R | R | **W** | - | - | - | - | - | - |
| `julien` | R | R | R | R | R | R | - | R | - | - | - | R |
| `zoe` | R | R | R | R | R | R | - | - | - | - | - | - |

> **No-`@all` variant**: `/.permissions` granting only `antoine: admin` and `etienne: admin` **and** `rh/.permissions` without the `"@all": read` line, used only by `L03`, `L08`, `A05` (`reset_depot sans-all`). Expected rights computed with these two files:
> - `prestataire` (`@dev`): `W` on `company-brain/`, `dev/`, `dev/sous-dossier/`, `dev/archives/`; `-` everywhere else (including `/`, `.org/`, `rh/` and `rh/archives/`, `users/`, `juridique/`).
> - `fantome` (no group): `-` everywhere -> **HTTP `403`** (empty view).

---

## 3. Scenario Catalog (Simplest to Most Complex)

Tracking status:
- `[ ]` to review together then implement / wire into CI
- `[~]` partially covered in existing harnesses (`tests/e2e/scenarios/` or `proxy-cases/`), to align on the `core` harness

---

### Block 0 — Direct Authentication (`dev`) and Read / Visibility (`L01`–`L14`)

Prerequisite: before any write, every user must receive only their exact view.

| ID | Status | Actor | Action | Expected Result (Client + Upstream) |
|---|---|---|---|---|
| **L01** | `[~]` | *(anonymous)* | `git ls-remote` without `Authorization` header | **HTTP `401`** with `WWW-Authenticate: Basic`; no objects received. |
| **L02** | `[~]` | `""`, `Alice`, `élodie`, `../bad` | `git ls-remote` with invalid username in `dev` mode | **HTTP `401`**; no objects received. |
| **L03** | `[~]` | `fantome` *(no-`@all` variant)* | `git clone` | **HTTP `403`** (no access / empty view); no empty repo served, `.org/` not exposed. |
| **L04** | `[~]` | `antoine` | `git clone` | **OK**: filtered view like any user's: sees `README.md`, `.org/`, `company-brain/`, `dev/**`, `rh/**` except `rh/direction/**` and `rh/archives/confidentiel/**`. **Absent**: `users/**`, `juridique/**`. `HEAD` differs from upstream (filtered commits). |
| **L05** | `[ ]` | `alice` | `git clone` | **OK**: sees `README.md`, `.org/`, `company-brain/`, `dev/**`, `rh/politique-rh.md`, `rh/archives/2025.md`, `rh/direction/annonce-publique/communique.md`, `users/alice/notes.md`, `juridique/statuts.md`. **Absent** (tree + objects + log): `rh/direction/grille-salaires.md`, `rh/direction/.permissions`, `rh/archives/confidentiel/**`, `users/bob/**`. |
| **L06** | `[~]` | `claire` | `git clone` | **OK**: sees `rh/**` except `rh/direction/**` and `rh/archives/confidentiel/**`; no hidden object or name in `git rev-list --all --objects`. |
| **L07** | `[~]` | `carole` | `git clone` | **OK**: sees all `rh/**` (including `rh/direction/grille-salaires.md` and `rh/archives/confidentiel/audit.md`). **Absent**: `users/alice/**`, `users/bob/**`, `juridique/**`. |
| **L08** | `[~]` | `prestataire` *(no-`@all` variant)* | `git clone` | **OK**: sees only `company-brain/**` and `dev/**`. **Absent**: `README.md`, `.org/**`, `rh/**`, `users/**`, `juridique/**`. |
| **L09** | `[ ]` | `zoe` *(no group, built-in `@all`)* | `git clone` | **OK**: sees `/` and all directories opened by `@all` without being listed in any group file; no restricted directory (`rh/direction/**`, `rh/archives/confidentiel/**`, `users/**`, `juridique/**`). |
| **L10** | `[ ]` | `claire`, `carole`, `bob` | Inspect `.permissions` after `clone` | Each user sees `.permissions` only for directories where they have at least `read` (`claire` sees `rh/.permissions`, never `rh/direction/.permissions`; `bob` sees `users/bob/.permissions`, never `users/alice/.permissions`). |
| **L11** | `[~]` | `bob` | `git fetch` and raw `POST /git-upload-pack` for hidden commit, tree, blob and abbreviated blob IDs | **Denied** for every alternate path, 0 hidden objects received. This verifies the native alternates barrier. |
| **L12** | `[~]` | `antoine`, `bob` | `git ls-remote` while upstream also has a `draft` branch and a `v1` tag | Output contains `HEAD` (-> `refs/heads/main`), `refs/heads/main`, visible `refs/heads/draft`, and visible `refs/tags/v1`. `git fetch origin draft` succeeds, while fetching the raw upstream OID fails. |
| **L13** | `[~]` | `alice` | Request to `.../depot.git:/.git`, `.../depot.git@<sha>.git`, `.../autre.git`, `.../depot.git/info/lfs/objects` | **HTTP `404`** after authentication. |
| **L14** | `[~]` | `antoine`, `bob` | An invalid `.permissions` exists at upstream HEAD (injected directly upstream), then fixed | While invalid: **HTTP `503`** for everyone (even a repository admin) and `GET /ready` = **`503`**. After fix: automatic recovery without restart. |

---

### Block 1 — Simple Actions: ADD a File (`A01`–`A16`)

Starting point: each user clones, creates a **new file** (absent upstream), commits, and runs `git push origin main`.

| ID | Status | Actor | Membership / role on target | Exact action (created file) | Expected client-side | Expected upstream-side |
|---|---|---|---|---|---|---|
| **A01** | `[ ]` | `bob` | `@dev` -> `write` on `dev/` | Creates `dev/nouveau.md` + push | **Accepted** (`rc=0`); `git fetch` without divergence | `HEAD` +1 linear commit; `dev/nouveau.md` created; hidden trees unchanged |
| **A02** | `[ ]` | `bob` | Inherits `write` from `dev/` | Creates `dev/sous-dossier/tuto.md` + push | **Accepted** | `HEAD` +1; `dev/sous-dossier/tuto.md` present |
| **A03** | `[ ]` | `bob` | Inherits `write` from `dev/` on a nonexistent subdirectory | Creates `dev/sprint-1/plan.md` + push | **Accepted** | `HEAD` +1; `dev/sprint-1/plan.md` present |
| **A04** | `[ ]` | `bob` | `dev/` gives `write`, `dev/archives/` gives `bob: read` (`inherit: true`) -> effective role = `max = write` | Creates `dev/archives/2026.md` + push | **Accepted** | `HEAD` +1; `dev/archives/2026.md` present |
| **A05** | `[ ]` | `prestataire` *(no-`@all` variant)* | `@dev` only -> `write` on `company-brain/`, no access on `/` or `rh/` | Creates `company-brain/guide.md` + push | **Accepted** | `HEAD` +1; `company-brain/guide.md` present; `README.md` and `rh/` unchanged |
| **A06** | `[ ]` | `alice` then `carole` | Local `admin` (`dev/` for `alice`, `rh/direction/` for `carole`) | `alice` creates `dev/adr.md`; `carole` creates `rh/direction/budget.md` | Both **Accepted** | `HEAD` +2; files present at expected paths |
| **A07** | `[ ]` | `alice` | `admin` of her personal space (`users/alice/`, `inherit: false`) | Creates `users/alice/todo.md` + push | **Accepted**; then `bob` runs `git fetch` and sees nothing (0 objects from `todo.md`) | `HEAD` +1; `users/alice/todo.md` present; `users/bob/` unchanged |
| **A08** | `[ ]` | `antoine` | Repository admin on an `inherit: false` directory that doesn't grant him (`juridique/`) | Creates `juridique/annexe.md` + push | **Denied**: `juridique/annexe.md: unauthorized: write not allowed on this path` (no override, ADR-019) | `HEAD` unchanged; `juridique/` unchanged |
| **A09** | `[ ]` | `alice` and `zoe` | `read` only on root `/` (via `@all`) | Create `note-racine.md` + push | **Denied**: `note-racine.md: unauthorized: write not allowed on this path` | `HEAD` unchanged |
| **A10** | `[ ]` | `bob`, `julien`, `zoe` | `read` only on target directory | `bob` creates `rh/intrus.md`; `julien` creates `dev/intrus.md`; `zoe` creates `company-brain/intrus.md` | **Denied**: `unauthorized` | `HEAD` unchanged |
| **A11** | `[ ]` | `bob` | `read` on `rh/`, nonexistent subdirectory | Creates `rh/nimportequoi/x.md` + push | **Denied**: `rh/nimportequoi/x.md: unauthorized: write not allowed on this path` | `HEAD` unchanged |
| **A12** | `[ ]` | `bob` then `alice` | `none` (existing hidden directory) | `bob` creates `rh/direction/x.md`; `alice` creates `users/bob/x.md` | **Denied** with **exact same code and message** as `A11` (`unauthorized`), never revealing whether the directory exists | `HEAD` unchanged; `rh/direction/` and `users/bob/` unchanged |
| **A13** | `[ ]` | `claire` | `write` on parent `rh/`, but **`none`** on `rh/direction/` (`inherit: false`) | Creates `rh/direction/x.md` + push | **Denied**: `rh/direction/x.md: unauthorized: write not allowed on this path` | `HEAD` unchanged; `rh/direction/` unchanged |
| **A14** | `[ ]` | `bob` vs `alice` | `bob` = `write` on `dev/`; `alice` = `admin` on `dev/` | Create `dev/secret/.permissions` (`inherit: false`, `grants: { alice: admin }`) + push | `bob`: **Denied (`unauthorized`)**; `alice`: **Accepted** | With `bob`: unchanged; with `alice`: `dev/secret/.permissions` present and enforced on next request |
| **A15** | `[ ]` | `carole` vs `antoine` | Group creation in `.org/groups/` | (a) `carole` creates `.org/groups/ops.yaml`; (b) `antoine` creates `.org/groups/ops.yaml`; (c) `antoine` creates `.org/groups/all.yaml` (reserved name) | (a) **Denied (`unauthorized`)**; (b) **Accepted**; (c) **Denied (`format`, `@all` is built-in)** | Only (b) adds `.org/groups/ops.yaml` |
| **A16** | `[ ]` | `carole` + `claire` | Isolation after adding to a closed directory | `carole` adds `rh/direction/secret-2026.md` + push; `claire` runs `git fetch` then a fresh clone | `carole`: `git fetch` without divergence; `claire`: neither file, commit, nor commit message appears | `HEAD` +1; `rh/direction/secret-2026.md` present |

---

### Block 2 — Simple Actions: DELETE a File (`S01`–`S11`)

Each user clones, deletes a file (`git rm`) or directory, commits, and runs `git push origin main`.

| ID | Status | Actor | Membership / role on target | Exact action | Expected client-side | Expected upstream-side |
|---|---|---|---|---|---|---|
| **S01** | `[ ]` | `bob` | `write` on `dev/` | `git rm dev/notes.md` + push | **Accepted**; `git fetch` without divergence | `HEAD` +1; `dev/notes.md` absent from `main`; other files intact |
| **S02** | `[ ]` | `bob` | Inherits `write` on `dev/sous-dossier/` | `git rm dev/sous-dossier/guide.md` + push | **Accepted** | `HEAD` +1; `dev/sous-dossier/guide.md` absent |
| **S03** | `[ ]` | `alice` | `admin` on `users/alice/` | `git rm users/alice/notes.md` + push | **Accepted** | `HEAD` +1; `users/alice/notes.md` absent; `users/bob/` unchanged |
| **S04** | `[ ]` | `carole` | `admin` on `rh/direction/` | `git rm rh/direction/grille-salaires.md` + push | **Accepted** | `HEAD` +1; file absent from `main` |
| **S05** | `[ ]` | `julien`, `bob`, `zoe` | `read` only on target | `julien` / `bob`: `git rm rh/politique-rh.md`; `zoe`: `git rm README.md` + push | **Denied**: `unauthorized` | `HEAD` unchanged; files still present |
| **S06** | `[ ]` | `alice` | `read` on reopened subdirectory `rh/direction/annonce-publique/` | `git rm rh/direction/annonce-publique/communique.md` + push | **Denied**: `unauthorized` | `HEAD` unchanged |
| **S07** | `[ ]` | `claire` | `write` on `rh/archives/`, **`none`** on hidden subdirectory `rh/archives/confidentiel/` | `git rm -r rh/archives` + push *(deletes everything she sees under `rh/archives/`)* | **Accepted** | `HEAD` +1; `rh/archives/2025.md` deleted; **`rh/archives/confidentiel/audit.md` and `rh/archives/confidentiel/.permissions` strictly intact** |
| **S08** | `[ ]` | `bob` vs `carole` | `bob` = `write` on `dev/`; `carole` = `admin` on `rh/direction/` | `bob`: `git rm dev/.permissions`; `carole`: `git rm rh/direction/.permissions` | `bob`: **Denied (`unauthorized`)**; `carole`: **Accepted** | With `carole`: `rh/direction/.permissions` deleted; `claire` sees `rh/direction/` **starting from that commit only** (no earlier version) |
| **S09** | `[ ]` | `antoine` | Repository admin | `git rm .org/identities.yaml` + push | **Denied**: `.org/identities.yaml: format: .org/identities.yaml is required` | `HEAD` unchanged; `.org/identities.yaml` intact |
| **S10** | `[ ]` | `antoine` | Repository admin | `git rm .org/groups/dev.yaml` (still referenced by `dev/.permissions`) + push | **Denied**: `format` (group still in use) | `HEAD` unchanged |
| **S11** | `[ ]` | `carole` vs `antoine` | Unreferenced group `.org/groups/inutile.yaml` (previously created) | `git rm .org/groups/inutile.yaml` + push | `carole`: **Denied (`unauthorized`)**; `antoine`: **Accepted** | Deleted only for `antoine` |

---

### Block 3 — Intermediate Actions: MODIFY a File (`M01`–`M30`)

Modifying existing files, multi-file commits, all-or-nothing, modifying `.permissions` and `.org/` files.

| ID | Status | Actor | Membership / context | Exact action | Expected client-side | Expected upstream-side |
|---|---|---|---|---|---|---|
| **M01** | `[ ]` | `bob` | `write` on `dev/` | Modifies `dev/notes.md` + push | **Accepted**; message and date preserved, author `bob`; `git fetch` without divergence. With another declared author: author and committer replaced by `bob`, warning to run `gfct sync` | `HEAD` +1; exact new content; other trees unchanged |
| **M02** | `[ ]` | `bob` | `write` on `dev/` (multiple commits in 1 push) | Commit 1 modifies `dev/choix-tech.md`, commit 2 modifies `dev/notes.md` + push | **Accepted** | `HEAD` +2 linear commits; messages/dates preserved |
| **M03** | `[ ]` | `julien`, `bob`, `alice` | `read` only on target | `julien` modifies `rh/politique-rh.md`; `bob` modifies `README.md`; `alice` modifies `juridique/statuts.md` + push | **Denied**: `unauthorized` | `HEAD` unchanged |
| **M04** | `[ ]` | `bob` | 2 files in the **same directory** (`write`) | 1 commit modifying `dev/choix-tech.md` and `dev/notes.md` + push | **Accepted** | `HEAD` +1; both files modified |
| **M05** | `[ ]` | `antoine` | 2 files in **2 different directories with the same readers** (`@all`) | 1 commit modifying `dev/notes.md` and `rh/politique-rh.md` + push | **Accepted** | `HEAD` +1; both files modified |
| **M06** | `[ ]` | `carole` (and `antoine`) | 2 files in **2 directories with different readers** (commit message protection) | `carole`: 1 commit modifying `rh/politique-rh.md` (`@all`) AND `rh/direction/grille-salaires.md` (`@rh-directors` only) + push | **Denied**: `different-readers` (instructs to split by directory); the same work in **2 separate commits** is **Accepted** | `HEAD` unchanged on mixed commit; `+2` on 2 separate commits |
| **M07** | `[ ]` | `bob` | **All-or-nothing**: 1 allowed path + 1 forbidden path in the same commit | 1 commit modifying `dev/notes.md` (`write`) + `rh/politique-rh.md` (`read`) + push | **Denied** with a single `unauthorized` line on `rh/politique-rh.md` (**never** `different-readers`) | `HEAD` unchanged; **`dev/notes.md` unmodified** |
| **M08** | `[ ]` | `claire` | **Multi-commit all-or-nothing**: 3 commits where only the 2nd is forbidden | Commit 1: modifies `rh/note-interne.md` (`write`); Commit 2: modifies `dev/notes.md` (`read`); Commit 3: modifies `rh/politique-rh.md` (`write`) + push | **Denied**: `dev/notes.md: unauthorized` | `HEAD` unchanged; **0 of the 3 commits** written |
| **M09** | `[ ]` | `bob` | `write` (not `admin`) on `dev/` | Modifies `dev/.permissions` (e.g. adds `julien: write` or `bob: admin`, with `inherit: true`) + push | **Denied**: `dev/.permissions: unauthorized` | `HEAD` unchanged |
| **M10** | `[ ]` | `alice` | Local `admin` on `dev/` | Modifies `dev/.permissions` to add `julien: write` (keeping `inherit: true`) + push | **Accepted**; then `julien` modifies `dev/notes.md` and pushes -> **Accepted** | `HEAD` +1 (then +1 for `julien`) |
| **M11** | `[ ]` | `claire` | **Self-elevation in the same push** (`write` on `rh/` at base commit) | Commit 1: adds `claire: admin` in `rh/.permissions`; Commit 2: creates `rh/prive/.permissions` + push | **Denied**: `rh/.permissions: unauthorized` (roles always evaluated at base commit H) | `HEAD` unchanged |
| **M12** | `[ ]` | `alice` | `admin` on `dev/`, but invalid or non-directory-granularity `.permissions` | Modifies `dev/.permissions` with: (a) broken YAML, (b) unknown key `foo: bar`, (c) unsupported `files:` key (directories only), (d) unknown role `owner`, (e) nonexistent group `@fantome`, (f) file > 64 KiB, (g) no `inherit` key, (h) `inherit: false` without any `admin` in the file | **Denied**: `dev/.permissions: format: ...`; (g) `format: inherit is required: write inherit: true or inherit: false`; (h) `format: inherit: false needs at least one admin in this file: repository admins don't see inside` | `HEAD` unchanged; service stays healthy (`/ready` = `200`) |
| **M13** | `[ ]` | `bob` | Non-admin pushing invalid `.permissions` (reason priority order) | Modifies `rh/.permissions` (or creates `rh/direction/.permissions`) with broken YAML + push | **Denied** with **`unauthorized` only** (not `format`, no leak) | `HEAD` unchanged |
| **M14** | `[ ]` | `carole` vs `antoine` | Modifying `.org/groups/rh.yaml` and the root `.permissions` | (a) `carole` adds `julien` to `.org/groups/rh.yaml`; (b) `antoine` adds `julien` to `.org/groups/rh.yaml`; (c) `antoine` pushes a root `.permissions` that grants `admin` to nobody | (a) **Denied (`unauthorized`)**; (b) **Accepted**; (c) **Denied**: `.permissions: format: the root .permissions must grant admin to at least one person (the repository admins)` | Only (b) modifies upstream |

| **M15** | `[ ]` | `bob` | Upstream has visible `alpha`, `zeta`, and `secret` branches plus an empty hidden-only branch, a tag on `main` and a tag on the hidden-only commit | `git ls-remote` advertises the three visible branches and the tag on `main`, and omits the hidden-only branch and its tag; fetches of visible refs succeed, the hidden-only branch and tag and raw upstream OIDs are refused | Upstream branch and tag refs remain unchanged |
| **M16** | `[ ]` | `antoine` | Two feature branches point to the same source commit as `main` | `feat/alpha` and `feat/zeta` are advertised and fetchable. Their filtered facet tips are identical to the `main` tip because the source vertex and main policy snapshot are shared | Upstream feature refs remain unchanged |
| **M17** | `[ ]` | `bob` | Explicit `ls-remote` request for two branch refs and a tag | `refs/heads/alpha`, `refs/heads/zeta` and `refs/tags/v1` are returned | Upstream refs remain unchanged |

### Main-governed Git operations

| ID | Actor | Client action | Expected result |
|---|---|---|---|
| **M18** | Bob | Fetch the raw upstream commit | Refused as unadvertised |
| **M19** | Bob | Fetch a visible main update | The new file is present |
| **M20** | Bob | Update a feature branch, then edit a read-only file | The first push preserves hidden content. The second fails without advancing the branch |
| **M21** | Bob | Create from the visible main tip, then from an orphan | Only the linear child is accepted |
| **M22** | Bob, Antoine | Delete main or an unchanged feature branch | Main is protected. Only the repository admin can delete the unchanged branch |
| **M23** | Bob | Force an amended commit onto main | Fixed fast-forward refusal |
| **M24** | Bob, Alice | Push a stale main tip after Alice advances it | Fetch first. Alice's commit remains intact |
| **M25** | Bob | Push two branch commands | Fixed branch refusal. Neither branch is created |
| **M26** | Antoine | Edit a nested `.permissions` or `.org/` file on a feature branch | Fixed policy refusal, including for a repository admin |
| **M27** | Bob, Claire | Delete branches with changes inside and outside Bob's writable scope | Only the branch entirely within scope is deleted |
| **M28** | Bob | Push a tag on a commit that is not on a visible branch yet | Fixed format refusal. No tag is created |
| **M29** | Bob | Create over a hidden-only branch | Opaque creation refusal, with no private OID, path or identity |
| **M30** | Bob, Carole | Rewrite with an exact lease, then retry after a hidden advance | The clean rewrite succeeds. The mixed range gets the fixed fast-forward refusal |

---

### Block 4 — Collisions & Attempts on Existing / Hidden Entries (`C01`–`C12`)

Cases where the user tries to add a file over something that already exists (visible or hidden), a name/case collision, or a concurrent addition.

| ID | Status | Actor | Situation | Exact action | Expected client-side | Expected upstream-side |
|---|---|---|---|---|---|---|
| **C01** | `[ ]` | `claire` (and `bob`) | **File created at exact path of an existing hidden file** (`rh/direction/grille-salaires.md` is invisible in her clone) | Creates `rh/direction/grille-salaires.md` with other content + push | **Denied**: `rh/direction/grille-salaires.md: unauthorized` | `HEAD` unchanged; real `grille-salaires.md` strictly intact |
| **C02** | `[ ]` | `claire` | **File created with exact name of an existing hidden directory** (`claire` has `write` on `rh/`, does not see `rh/direction/`) | Creates a **file** named `rh/direction` + push | **Denied**: `rh/direction: unauthorized` *(critical safeguard: without slashless exclusion + gateway check, facet-engine would overwrite the hidden directory!)* | `HEAD` unchanged; `rh/direction/` directory and `grille-salaires.md` intact |
| **C03** | `[ ]` | `claire` | **File created with exact name of a hidden subdirectory** (`rh/archives/confidentiel/`) | Creates a **file** named `rh/archives/confidentiel` + push | **Denied**: `rh/archives/confidentiel: unauthorized` | `HEAD` unchanged; `rh/archives/confidentiel/audit.md` intact |
| **C04** | `[ ]` | `claire` | **File created inside a hidden subdirectory** | Creates `rh/archives/confidentiel/faux.md` + push | **Denied**: `unauthorized` | `HEAD` unchanged; `rh/archives/confidentiel/` intact |
| **C05** | `[ ]` | `alice` | **Collision on another user's personal space** | Creates a file `users/bob` or `users/bob/notes.md` + push | **Denied**: `unauthorized` | `HEAD` unchanged; `users/bob/` intact |
| **C06** | `[ ]` | `claire` | **Case variant of a hidden directory** | Creates `rh/Direction/plan.md` + push | **Denied**: `rh/Direction/plan.md: unauthorized` | `HEAD` unchanged |
| **C07** | `[ ]` | `claire` | **Case variant of an existing readable file** (`rh/politique-rh.md` already exists) | Creates `rh/Politique-RH.md` + push | **Denied**: `rh/Politique-RH.md: unauthorized` | `HEAD` unchanged |
| **C08** | `[ ]` | `alice` vs `claire` | **Case variant of `.permissions`** | (a) `alice` (`admin` `dev/`) creates `dev/.Permissions`; (b) `claire` creates `rh/direction/.Permissions` | (a) **Denied**: `dev/.Permissions: format: reserved name...`; (b) **Denied**: `rh/direction/.Permissions: unauthorized` (sole reason) | `HEAD` unchanged |
| **C09** | `[ ]` | `bob` | **Two paths differing only by case in the same push** | Creates `dev/Brouillon.md` and `dev/brouillon.md` in one push | **Denied**: `format: ambiguous name` | `HEAD` unchanged |
| **C10** | `[ ]` | `alice` then `bob` | **Concurrent add on a file created in the meantime (stale view)** | `bob` clones (H1); `alice` creates `dev/spec.md` and pushes (H2); `bob` also creates `dev/spec.md` on H1 and pushes | **Denied**: `fast-forward` (run `gfct sync` then push again, or `git pull --rebase` for a shallow clone); after sync/rebase + local resolution + push -> **Accepted** | On `bob`'s 1st push: `HEAD == H2`, `alice`'s `dev/spec.md` intact |
| **C11** | `[ ]` | `carole` then `bob` | **Allowed add while a hidden commit advanced `main`** | `bob` clones (H1); `carole` adds `rh/direction/pv.md` (H2, invisible to `bob`); `bob` adds `dev/feature.md` from H1 and pushes | **Accepted** (`bob`'s view did not change) | `HEAD` = H3 whose parent is **H2**; both `rh/direction/pv.md` AND `dev/feature.md` are present |
| **C12** | `[~]` | `alice` and `bob` | **Two concurrent pushes in parallel** | `alice` creates `users/alice/p.md` and `bob` creates `users/bob/p.md` in parallel from H1 | At least 1 succeeds; the other gets a clean refusal (`upstream`), then succeeds after `git pull --rebase` + push | Linear history, both files present, hidden directories intact |

---

### Block 5 — Advanced Actions: Moves (`git mv`), Git Protocol & Dynamic Permissions (`X01`–`X16`)

| ID | Status | Actor | Category | Exact action | Expected client-side | Expected upstream-side |
|---|---|---|---|---|---|---|
| **X01** | `[ ]` | `bob` | Simple rename | `git mv dev/notes.md dev/notes-v2.md` + push | **Accepted** | `HEAD` +1; exact rename upstream |
| **X02** | `[ ]` | `bob` | Move `write` -> `read` | `git mv dev/notes.md rh/notes.md` + push | **Denied**: `rh/notes.md: unauthorized` | `HEAD` unchanged |
| **X03** | `[ ]` | `bob` | Move `read` -> `write` | `git mv rh/politique-rh.md dev/politique-rh.md` + push | **Denied**: `rh/politique-rh.md: unauthorized` | `HEAD` unchanged |
| **X04** | `[ ]` | `carole` | **Exact move into a restricted directory** (`readers(dest) ⊂ readers(src)`) | `git mv rh/note-interne.md rh/direction/note-interne.md` (without changing content) + push | **Accepted**; in a fresh clone by `claire` and `julien`, `rh/note-interne.md` and its older versions disappear completely | `HEAD` +1; exact rename upstream |
| **X05** | `[ ]` | `carole` | **Move + edit** into a restricted directory in 1 single commit | `git mv rh/note-interne.md rh/direction/note-interne.md` + edit file in the same commit + push | **Denied**: `different-readers` (instructs to do `git mv` alone then edit in a following commit) | `HEAD` unchanged |
| **X06** | `[ ]` | `carole` | **Move into a more open directory** | `git mv rh/direction/grille-salaires.md rh/grille-salaires.md` + push | **Denied**: `different-readers` | `HEAD` unchanged |
| **X07** | `[~]` | Alice, Bob | Protected references | Push a tag with an unpublished commit, or delete main | Fixed format and branch refusals | All refs unchanged |
| **X08** | `[ ]` | `bob` | **Force push** | `git commit --amend` then `git push --force origin main` | **Denied**: `fast-forward` | `HEAD` unchanged |
| **X09** | `[ ]` | `bob` | **Push options** | `git push -o force origin main` and `git push -o base=main origin main` (including forged client sending push-options unadvertised) | **Denied**; no option forwarded to `FacetEngine` | `HEAD` unchanged; hidden commits intact |
| **X10** | `[ ]` | `bob` | **Merge commit** | Creates a merge commit (2 parents) on `dev/` + push | **Denied**: `merge: replay your work with git pull --rebase` | `HEAD` unchanged |
| **X11** | `[ ]` | `bob` | **Symlink & submodule** | (a) `ln -s ../rh/direction/grille-salaires.md dev/lien` + push; (b) add `.gitmodules` + gitlink entry `dev/sm` + push | **Denied**: `format: symlinks and submodules are not allowed` | `HEAD` unchanged |
| **X12** | `[ ]` | `bob` | **File size limit** | File > 100 MiB in `dev/` (or in a hidden directory -> `unauthorized` only) | **Denied**: `file-too-large` (or `unauthorized` if hidden directory) | `HEAD` unchanged |
| **X13** | `[~]` | `antoine` + `claire` | **Dynamic grant & time cutoff** | `claire` clones; `antoine` adds `claire` to `.org/groups/rh-directors.yaml` (commit G); `claire` runs `git pull --ff-only` then inspects `git log -- rh/direction` | `git pull --ff-only` succeeds; `rh/direction/` appears **starting from G only** (no earlier version or message); `claire` can now write in `rh/direction/` | Consistent history |
| **X14** | `[~]` | `antoine` + `carole` | **Dynamic revocation** | `carole` has a clone; `antoine` removes `carole` from `.org/groups/rh-directors.yaml` (commit R); `carole` runs `git fetch`, a fresh clone, and attempts a push to `rh/direction/grille-salaires.md` | `git fetch` shows `(forced update)`; fresh clone has no trace of `rh/direction/`; push **Denied (`unauthorized`)** | `rh/direction/` intact |
| **X15** | `[ ]` | `claire` + `antoine` | **Revocation during an in-flight push** | Checks for `claire`'s push to `rh/` read H1; before final direct write, `antoine` removes `claire` from `@rh` (H2) | `claire`'s push **Denied (`fast-forward` / `fetch first`)** | `HEAD == H2`, nothing from `claire`'s push written |
| **X16** | `[ ]` | `claire` + `antoine` | **Branch rolled back before write (#91)** | Rights checked on H1 (after granting `claire` access to `@dev`), then upstream `main` rolls back to H0 before the conditioned direct write | `claire`'s push **Denied (`fast-forward` / `fetch first`)**, never `"push outcome unknown"` | `HEAD == H0`, nothing from `claire`'s push written |

---

## 4. Recorded Architecture Decisions

1. **Directory granularity only**: no `files:` (any `files:` key is rejected with `format`).
2. **Deleting a directory with a hidden subdirectory (`S07`)**: accepted for visible files; any hidden subdirectory is strictly preserved upstream.
3. **Built-in `@all`**: every authenticated user is automatically covered by `@all`, with no `.org/groups/all.yaml` file (that name is reserved and rejected). `.org/` is writable only by repository admins and is not exposed when the view is empty (`403`).
4. **Repository admins ([ADR-019](../../docs/adr/ADR-019-repository-admins-from-root-permissions.md))**: the people granted `admin` in the root `.permissions`; no override inside closed folders; a push must leave at least one of them, write `inherit` in every folder `.permissions`, and name an `admin` in every `inherit: false` file (`format` otherwise).
5. **Agents out of scope**: no `agent-*` accounts or `.org/agents.yaml` in this scope.
6. **Refusal format and priority**: `remote: git-acl: denied: <path>: <code>: <explanation>`; strict priority `unauthorized` > `format` > `different-readers`, zero existence leaks.
7. **E2E vs Railway deployment separation**: the CI E2E harness runs in `IDENTITY_PROVIDER=dev` (no OIDC) against a local containerized Git repo; the private Railway deployment uses the same generic Docker image (published only to a private registry) in `IDENTITY_PROVIDER=oidc`.
