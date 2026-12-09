## Why

Le SaaS GitFacet sert plusieurs organisations depuis une même passerelle. Il lui faut un **plan de contrôle** qui sache, pour chaque demande, quel dépôt GitHub appartient à quelle organisation Clerk, si l'utilisateur en est membre, et avec quel jeton lire et écrire ce dépôt. Jusqu'ici `web/` lisait un dépôt de démonstration en dur, émettait un jeton Git depuis une page (`/git-token`) et reposait sur Neon. Le plan directeur (`docs/design/saas-multitenant-blueprint.md`, §4) et le plan de remédiation (`docs/security/remediation-plan.md`, lot E et §7) fixent la cible.

## What Changes

- **Postgres Railway par `pg`** à la place de `@neondatabase/serverless` ; lanceur de migrations `web/db/migrate.mjs` avec verrou de session et empreintes SHA-256 ; migration `0002_github_installations.sql` (installations, livraisons de webhook, colonnes de `workspace_repos`, contraintes SEC-24.3 et SEC-24.4).
- **GitHub App publique `GitFacet`** : installation avec `state` signé, preuve d'accès (`GET /user/installations`), preuve d'administration du compte GitHub, rôle Clerk revérifié ; rattachement par choix quand GitHub ne renvoie pas d'`installation_id` ; synchronisation depuis GitHub ; webhook signé, avec anti-rejeu.
- **Jetons d'installation limités à un seul dépôt** (`contents: write`, `metadata: read`), en mémoire vive seulement, 50 minutes au plus.
- **Interface interne I4** `POST /api/internal/repo-token` : champs `branch` et `expires_at`, entrée `refresh`, réponse à coût constant, secret comparé par empreintes (rotation par `INTERNAL_API_SECRET_PREVIOUS`), corps JSON de 4 Kio au plus. **`GET /api/health`**.
- **Interface** : tableau de bord par organisation Clerk, page de dépôt avec les commandes `gfct auth login` et `git clone`, page de choix du compte. **`/git-token` supprimée** (remplacée par `gfct`).
- **Durcissement** : Clerk exigé partout par défaut, en-têtes de sécurité, vrai `cn()`, image Docker autonome non-root, `web/vercel.json` supprimé.

## Capabilities

### New Capabilities

- `plan-de-controle-web` : rattachement des dépôts GitHub aux organisations Clerk et délivrance des jetons à la passerelle SaaS.

### Modified Capabilities

Aucune.

## Impact

- Code : `web/` seulement.
- Passerelle SaaS (lot B) : consomme l'interface I4 et `/api/health` ; format inchangé par rapport au plan.
- Exploitation : nouvelles variables d'environnement (voir `web/README.md`), une GitHub App par environnement.
