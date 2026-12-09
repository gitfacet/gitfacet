# git-acl (distribution autonome)

Ce dossier est généré automatiquement par `dist/assemble.sh` (via `.github/workflows/cd-dist.yml`)
pour simuler le futur dépôt de distribution autonome de `git-acl`, contenant uniquement le code
source du serveur et le packaging Docker/Railway (sans CLI, ni bancs E2E, ni documentation interne).

- Construction locale : `docker build -t git-acl .`
- Lancement Compose : `docker compose up --build` (après copie de `git-acl.example.env` vers `git-acl.local.env`)
- Déploiement Railway : assuré par `.github/workflows/cd-railway.yml` à partir de ce dossier seul (`railway.toml` + `Dockerfile`).
