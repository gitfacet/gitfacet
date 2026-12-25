# Manual Reference E2E Test Plan — Onboarding & CLI (`staging` and `demo`)

Reference checklist to follow before and during every manual validation pass on `staging` and `demo`. UI labels, workspace routes, and CLI commands match the shipped `web/` and `cli/` implementations.

## Target Environments

| Environment | Web / Better Auth Issuer | Git Gateway | Scope |
|---|---|---|---|
| **Staging (primary)** | `https://staging.gitfacet.com` | `https://git-staging.gitfacet.com` | Full onboarding, web UI, multi-tenant ACLs, `gfct` CLI, and multi-branch checks |
| **OSS Demo** | `https://gitfacet.com` | `https://demo.gitfacet.com` | Single-tenant smoke check (`gitfacet/e2e-tenant-a`) against the production issuer |
| **Production** | `https://gitfacet.com` | `https://git.gitfacet.com` | Never used for destructive manual QA |

---

## 0. Prerequisites & Clean Reset (Before Every Campaign)

### 0.1 Tooling & Endpoint Health
- [ ] Verify `gfct` is available locally (`gfct --version`; otherwise run `cargo install --path cli` from the repository root).
- [ ] Confirm `staging` and `demo` respond HTTP `200`:
  ```bash
  curl -fsS https://staging.gitfacet.com/api/health && echo
  curl -fsS -o /dev/null -w "git-staging /ready: %{http_code}\n" https://git-staging.gitfacet.com/ready
  curl -fsS -o /dev/null -w "demo /ready: %{http_code}\n" https://demo.gitfacet.com/ready
  ```

### 0.2 Full Reset Before Re-Running Onboarding from Scratch
GitFacet enforces a one-workspace-per-GitHub-installation binding (otherwise redirecting with `already_linked`). Before starting a fresh onboarding pass:

1. **Disconnect the previous GitHub installation in staging**:
   - [ ] Open `https://staging.gitfacet.com/<previous-workspace>/settings/repositories` and click **Disconnect** → **Confirm** on the GitHub installation card.
   - [ ] *(Optional, to test a clean first-time App install)*: on GitHub, open *Settings → Applications → Installed GitHub Apps → GitFacet Staging* and click **Uninstall**.
2. **Reset disposable GitHub test repositories**:
   - [ ] Delete or archive disposable repositories from earlier passes (`qa-create-*`, `qa-link-*`).
   - [ ] Create a private disposable repository **`<owner>/qa-link-existing`** (for Scenario 2.1) with one initial commit on `main` containing `README.md`, `dev/notes.md`, and `direction/secret.md` — **without** `.org/` or `.permissions`.
3. **Isolate the browser session**:
   - [ ] Open an incognito/private browser window (or sign out of `staging.gitfacet.com`) so the enrollment link starts unauthenticated.
4. **Clear all stored `gfct` profiles and local clones for the test gateways**:
   ```bash
   gfct auth logout --url https://git-staging.gitfacet.com --all
   gfct auth logout --url https://demo.gitfacet.com --all
   rm -rf /tmp/gfct-manual-*
   gfct auth whoami
   ```
   - [ ] **Expected**: `--url <gateway> --all` clears every stored profile for that origin and unsets its Git credential helper without affecting other gateways; `gfct auth whoami` shows zero remaining profiles on `git-staging.gitfacet.com` and `demo.gitfacet.com`.

---

## 1. Onboarding A — Create a New Repository (*Create a new repository*)

**Goal**: Verify Better Auth sign-up, workspace creation, GitHub App installation, and initialization of a brand-new empty repository created from onboarding.

### 1.1 Open Sign-Up and Approval
- [ ] Signed out, open `https://staging.gitfacet.com/sign-up` and create an account with an address that has no invitation or enrollment, then enter the emailed code.
- [ ] **Expected**: `/onboarding` shows **Your account is waiting for approval** with that address, and no way to create a workspace. When Slack is configured, the form-submissions channel gets one message about the new account.
- [ ] As a GitFacet admin, open `/admin`.
- [ ] **Expected**: The account is listed under **Waiting for approval**, and in `gfct admin pending`.
- [ ] Click **Approve**.
- [ ] **Expected**: The account leaves the list, a **Pending** enrollment appears, and the email arrives. Back on `/onboarding`, the person can create a workspace.
- [ ] Signed out, open `/request-access` and submit an email (and optionally a reason).
- [ ] **Expected**: **You're on the list**, and the request is posted to the form-submissions Slack channel.

### 1.2 Enrollment and Sign-Up (`/admin` → `/enroll/<id>`)
- [ ] As a GitFacet admin (owner or admin of the workspace pinned by `GITFACET_ADMIN_ORG_ID`), open `https://staging.gitfacet.com/admin` and enroll a test email address (e.g. `qa+1@example.com`).
- [ ] **Expected**: The enrollment is listed as **Pending**; the email arrives (or use **Copy link**).
- [ ] Signed out, open the enrollment link, then **Create an account** with that same address.
- [ ] Enter first/last name and a password (at least 10 characters), then submit.
- [ ] Enter the 6-digit email verification code and click **Verify and continue**.
- [ ] **Expected**: Automatic redirect to `https://staging.gitfacet.com/onboarding` on the **Workspace** step.

### 1.3 `Workspace` Step
- [ ] Enter a workspace name (e.g. `QA <date>`) and submit.
- [ ] **Expected**: Workspace `<workspace>` is created and onboarding advances to **GitHub**; on `/admin` the enrollment shows **Workspace created**. The same account cannot create a second workspace.

### 1.4 `GitHub` Step
- [ ] Click **Connect GitHub**.
- [ ] On GitHub, install **GitFacet Staging** on your test account or organization (choose **Only select repositories** if you also want to verify selective repository access).
- [ ] **Expected**: Redirect back to `/onboarding` with the installation shown as connected (`CheckCircle2`), then click **Choose repositories**.

### 1.5 `Repositories` Step — "Create a new repository" Path
- [ ] Open **Create a new repository** (opened automatically if no repository is accessible yet).
- [ ] Select the GitHub account, enter repository name `qa-create-01`, keep **Private repository** checked.
- [ ] Follow the numbered instructions:
  1. Click **Create it on GitHub** → create the repository **empty** on GitHub (do not initialize with README or `.gitignore`).
  2. *(If the App uses `Only select repositories`)* click **Give GitFacet access to it** on GitHub and grant access to `<owner>/qa-create-01`.
  3. Return to GitFacet and click **Refresh** → `<owner>/qa-create-01` appears in the repository list.
- [ ] Enable the toggle (`RepoToggle`) on `<owner>/qa-create-01`. With **Only select repositories**, it is already on: repositories you chose on GitHub are served as soon as they appear (by design, `web/lib/github-sync.ts`).
- [ ] Click **Set up your access** → complete **Verify my GitHub access** on GitHub if prompted.
- [ ] In the **Add yourself to `<owner>/qa-create-01`** dialog:
  - Verify the diff preview (`empty_repo`: `.org/identities.yaml` v3 with your `sub` and `email`, root `.permissions` with `"@all": read` and `<your-name>: admin`, and `README.md`).
  - Click **Commit**.
- [ ] **Expected**: Status changes to `You have access as <your-name>`, and three initialization commits appear on `main` in GitHub.

### 1.6 `Team` → `Done` Steps
- [ ] Click **Invite your team**.
- [ ] *(Recommended for Section 3)* Invite a second test email address, or click **Skip for now** → **Finish**.
- [ ] **Expected**: The **Your workspace is ready** screen displays the exact copy-paste commands:
  - `gfct auth login --url https://git-staging.gitfacet.com/<workspace>/gh/<owner>/qa-create-01.git`
  - `git clone https://git-staging.gitfacet.com/<workspace>/gh/<owner>/qa-create-01.git`

---

## 2. Onboarding B — Link an Existing GitHub Repository

**Goal**: Verify that connecting a repository with existing history initializes access files cleanly without modifying existing content or overwriting team entries.

### 2.1 Case A — Existing Repository Without `.org/` or `.permissions` (`needs_bootstrap`)
- [ ] Open `https://staging.gitfacet.com/onboarding?step=repos` (or `/<workspace>/settings/repositories`).
- [ ] Click **Add repositories on GitHub** → grant **GitFacet Staging** access to `<owner>/qa-link-existing` → return and click **Refresh**.
- [ ] Enable the toggle (`RepoToggle`) on `<owner>/qa-link-existing`.
- [ ] Click **Set up your access** (and **Verify my GitHub access** if prompted), confirm the preview diff only creates `.org/identities.yaml` and root `.permissions`, then click **Commit**.
- [ ] **Expected**:
  - One commit `chore(onboarding): initialize GitFacet access for <your-name>` lands on `main` in GitHub.
  - Existing `README.md`, `dev/notes.md`, and `direction/secret.md` remain untouched.
  - Repository status reads `You have access as <your-name>`.

### 2.2 Case B — Repository Already Initialized Missing Your Account (`needs_member`)
- [ ] *(Optional)* Enable a repository that already has `.org/identities.yaml` (or legacy `.org/users.yaml` v2) managed by another admin, without your email/subject.
- [ ] Click **Set up your access** (or **Add yourself** on `/<workspace>/gh/<owner>/<repo>`).
- [ ] **Expected**: The preview shows only your own added lines (without disclosing other existing directory entries) and grants `<your-name>: admin` on root `.permissions` (the directory itself marks no admins, ADR-019); committing preserves existing rules and members.

### 2.3 Web Reader, Members & Integrations Verification
- [ ] Open `/<workspace>/gh/<owner>/qa-link-existing` and browse files via `/read/...`.
- [ ] As a workspace admin, pick someone in **View as**, above the file tree: a bar names them, and the tree and pages only show what they can open. Each folder has an icon for that person's rights: full access, edit or view. **Back to my view** restores yours. A plain member has no **View as**.
- [ ] Open `/<workspace>/settings/team` (**Members**): workspace members, invitations, and the repositories each person is in.
- [ ] In the repository sidebar, open **People & service accounts** (`/read/.org/identities`) and verify:
  - **People**: each name with its GitFacet account; **Add person** asks for an email, then offers to add their workspace account, or to add them and invite them to GitFacet; **Link account** on an entry that only has an email.
  - **Invite to GitFacet** on an entry without an account asks to confirm, then shows it as invited. Only a workspace admin sees it. **Members** opens the workspace's accounts.
  - **Service accounts**: `agent-*` creation and per-job secret minting/revocation.
  - Someone without Full access on the root sees the page without any of these actions, and someone who can't read the root gets "No page here".
  - **View as** also lists the repository's service accounts.
- [ ] Open **Integrations** in the top bar and verify its four pages: **AI assistant**, **Git** (the repository picker changes the clone command), **Service accounts**, and **Tokens** (coming soon).
- [ ] As a plain member, the workspace menu has **Members** but no **Settings**, `/<workspace>/settings` opens Members, and the Git page only offers repositories they can read.

---

## 3. Signed-In Daily Workflow — CLI Operations (`gfct`) on Staging

**Goal**: Once signed in through onboarding, exercise every daily Git and CLI workflow exclusively via `gfct` and `git`: filtered reads, write denials, multi-branch lifecycle (`#118`), profile switching, and logout/revocation.

### 3.1 CLI Sign-In
```bash
URL="https://git-staging.gitfacet.com/<workspace>/gh/<owner>/qa-link-existing.git"
gfct auth login --url "$URL"
gfct auth whoami
```
- [ ] **Expected**:
  - Browser opens `staging.gitfacet.com` (reuses active session, returns to loopback `127.0.0.1` callback).
  - `gfct auth whoami` prints `token: valid`, `email: <your-email>`, `mode: browser`, and `issuer: https://staging.gitfacet.com/api/auth`.
- [ ] *(Optional)* Test headless device authorization:
  ```bash
  gfct auth login --url "$URL" --device
  ```
  and submit the displayed code at `https://staging.gitfacet.com/device`.

### 3.2 Configure Test ACL Zones & a Second Identity
- [ ] Create the restricted second identity in the web UI first (so its commit to `.org/identities.yaml` lands on `main` before you clone):
  - **Option A — Service Account** *(fastest, single-browser)*: open `/<workspace>/gh/<owner>/<repo>/read/.org/identities`, select the owner, enter only the suffix `qa` in the **Name** input (the `agent-` prefix is fixed and produces `agent-qa`), submit to commit, then click **Add a secret** and save `GITFACET_CLIENT_ID` and `GITFACET_CLIENT_SECRET`. *(Remember: `@all` excludes `type: service` accounts, so you must explicitly grant `agent-qa: read` at the root and `agent-qa: write` on `dev/`.)*
  - **Option B — Second human user**: accept the workspace invitation from Step 1.6, then add that person to `.org/identities.yaml` (via the same page or Git) as `bob`, without Full access on the root `.permissions`.
- [ ] Clone as your repository admin profile and configure the ACL zones on `main`:
  ```bash
  git clone "$URL" /tmp/gfct-manual-admin
  cd /tmp/gfct-manual-admin
  ```
  - `/.permissions`: `"@all": read` and `<your-admin-name>: admin` (also add `agent-qa: read` if using Option A)
  - `dev/.permissions`: `version: 2`, `grants: { agent-qa: write }` (or `bob: write`)
  - `direction/.permissions`: `version: 2`, `inherit: false`, `grants: { <your-admin-name>: admin }`
  ```bash
  git add -A && git commit -m "setup: qa ACL zones" && git push origin main
  ```
- [ ] **Expected**: Push accepted on `main`.

### 3.3 Filtered Clone as the Second Identity
- With **Service Account** (`Option A`):
  ```bash
  GITFACET_CLIENT_ID="<id>" GITFACET_CLIENT_SECRET="<secret>" \
    gfct auth login --url "$URL" --profile qa-writer
  gfct auth whoami --url "$URL"
  git clone "$URL" /tmp/gfct-manual-writer
  ```
- *(Or with a second human user: run `gfct auth login --url "$URL" --profile qa-writer` using a private browser session, then `git clone`.)*
- [ ] **Expected**:
  - `README.md` and `dev/notes.md` are present in `/tmp/gfct-manual-writer`.
  - `direction/` is **absent** from both the working tree and `git -C /tmp/gfct-manual-writer log --all --stat`.

### 3.4 Authorized Writes, Security Denials, and `main` Protection
Run from `/tmp/gfct-manual-writer` (`qa-writer` active profile):

1. **Authorized write to `main`**:
   ```bash
   cd /tmp/gfct-manual-writer
   printf 'qa line\n' >> dev/notes.md
   git add dev/notes.md && git commit -m "qa: allowed write in dev/"
   git push origin main
   ```
   - [ ] **Expected**: Push accepted and visible in `/tmp/gfct-manual-admin` after `git pull`.
2. **Unauthorized path write**:
   ```bash
   mkdir -p direction && printf 'secret\n' > direction/intrus.md
   git add direction/intrus.md && git commit -m "qa: intrusion"
   git push origin main
   ```
   - [ ] **Expected**: Refused (`remote: git-acl: denied: direction/intrus.md: unauthorized: write not allowed on this path`). Reset locally: `git reset --hard HEAD~1`.
3. **Editing `.permissions` without `admin` right**:
   ```bash
   printf '\n# edit\n' >> dev/.permissions
   git add dev/.permissions && git commit -m "qa: permissions edit"
   git push origin main
   ```
   - [ ] **Expected**: Refused (`unauthorized`). Reset locally: `git reset --hard HEAD~1`.
4. **Tag push with an unpublished commit, and force-push on `main`**:
   ```bash
   printf 'tag\n' >> dev/notes.md && git commit -qam "qa: unpublished"
   git push origin HEAD:refs/tags/v-qa
   git commit --amend -m "qa: rewrite" --allow-empty
   git push --force origin HEAD:main
   ```
   - [ ] **Expected**: Tag refused (`format: this push carries more than the tag itself: run git fetch, then push the tag again`), force-push to `main` refused (`fetch first`). Reset locally: `git reset --hard origin/main`.

### 3.5 Multi-Branch Lifecycle (`#118`)
Continuing from `/tmp/gfct-manual-writer` (not a repository admin):

1. **Feature branch creation by authorized writer**:
   ```bash
   git checkout -b feat/qa-branch
   printf 'feature qa\n' >> dev/notes.md
   git add dev/notes.md && git commit -m "qa: feat branch commit"
   git push origin HEAD:refs/heads/feat/qa-branch
   git ls-remote origin
   ```
   - [ ] **Expected**: Creation accepted; `git ls-remote origin` lists `refs/heads/main` and `refs/heads/feat/qa-branch` (no tags). On GitHub, `direction/secret.md` remains intact on `feat/qa-branch`.
2. **Branch deletion denied to someone who isn't a repository admin**:
   ```bash
   git push origin :refs/heads/feat/qa-branch
   ```
   - [ ] **Expected**: Refused (`unauthorized`).
3. **Super-admin deletion & default-branch protection**:
   ```bash
   gfct auth switch --url "$URL" --profile <your-admin-profile>
   cd /tmp/gfct-manual-admin
   git fetch origin
   git push origin :refs/heads/feat/qa-branch
   git push origin :main
   ```
   - [ ] **Expected**: `:refs/heads/feat/qa-branch` is deleted upstream (`git ls-remote origin` and GitHub show only `main`); `:main` deletion is refused (`the default branch cannot be deleted`).

### 3.6 CLI Logout & Service Account Revocation
```bash
gfct auth logout --url "$URL" --all
gfct auth whoami --url "$URL"
GIT_TERMINAL_PROMPT=0 git -c credential.helper= -C /tmp/gfct-manual-admin ls-remote origin
```
- [ ] **Expected**:
  - `--all` removes **both** stored profiles (the admin profile and `qa-writer`) for that gateway origin and unsets its Git credential helper (`gfct auth logout --url "$URL"` without `--all` would fall back to `qa-writer`, keeping Git reads working); `gfct auth whoami --url "$URL"` exits non-zero with `not logged in to https://git-staging.gitfacet.com`.
  - `GIT_TERMINAL_PROMPT=0 git -c credential.helper= -C /tmp/gfct-manual-admin ls-remote origin` fails authentication (`401` / terminal prompt suppressed, without falling back to an OS keychain helper).
- [ ] *(If testing Option A Service Account)*: in `/<workspace>/gh/<owner>/<repo>/read/.org/identities`, click **Revoke** on the secret created in Section 3.2 and confirm `GITFACET_CLIENT_ID=... GITFACET_CLIENT_SECRET=... gfct auth login --url "$URL"` fails.

---

## 4. OSS Demo Smoke Test (`https://demo.gitfacet.com`)

**Goal**: Confirm the public OSS demo works end to end with the production Better Auth issuer (`https://gitfacet.com/api/auth`) against `gitfacet/e2e-tenant-a`.

1. **Production Better Auth account**:
   - Use a verified maintainer email listed in `gitfacet/e2e-tenant-a`'s `.org/users.yaml` whose name has `admin` in the root `.permissions` (so the tester is a repository admin and can create and delete temporary test branches).
   - [ ] Ensure that maintainer email is signed up and verified on `https://gitfacet.com` (to create its workspace, approve or enroll it from `/admin`).
2. **CLI sign-in, filtered clone, and non-destructive multi-branch check**:
   ```bash
   gfct auth login --url https://demo.gitfacet.com
   gfct auth whoami --url https://demo.gitfacet.com
   git clone https://demo.gitfacet.com/gitfacet/e2e-tenant-a.git /tmp/gfct-manual-demo
   cd /tmp/gfct-manual-demo
   git ls-remote origin
   git checkout -b test-demo-qa
   printf 'demo qa\n' >> dev/demo-qa.md
   git add dev/demo-qa.md && git commit -m "qa: demo branch test"
   git push origin HEAD:refs/heads/test-demo-qa
   git push origin :refs/heads/test-demo-qa
   ```
- [ ] **Expected**: Production OIDC login succeeds, clone succeeds, `test-demo-qa` creation and deletion by the repository admin both succeed, and `main` stays unchanged.
- [ ] Clean up demo credentials and temporary clone:
  ```bash
  gfct auth logout --url https://demo.gitfacet.com --all
  rm -rf /tmp/gfct-manual-demo
  ```

---

## 5. Post-Campaign Cleanup & Campaign Log

### Post-Campaign Cleanup
- [ ] Delete disposable GitHub test repositories (`qa-create-01`, `qa-link-existing`, or reset `qa-link-existing` to a clean no-`.org` initial commit for the next campaign).
- [ ] Disconnect or clean up the temporary `qa-<date>` workspace on `staging.gitfacet.com` if no longer needed.
- [ ] Confirm zero lingering local clones or tokens (`rm -rf /tmp/gfct-manual-*`, `gfct auth whoami`).

### Campaign Log

| Date | Commit / Release | Tester | Envs | Onboarding A | Onboarding B | CLI & M1–M3 | Demo | Follow-ups / Issues |
|---|---|---|---|---|---|---|---|---|
| 2026-12-15 | `041602b2` | `<tester>` | `staging` + `demo` | _Pending_ | _Pending_ | _Pending_ | _Pending_ | |
