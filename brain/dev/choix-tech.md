# Choix techniques — Acme (fictif)

> Document de test. Décisions inventées pour le dossier `brain/`.
> Format ADR (Architecture Decision Record) · Propriétaire : équipe plateforme (`#dev`)

## ADR-001 — Frontend : Next.js (App Router) + TypeScript

- **Statut** : accepté (2026-03)
- **Contexte** : plusieurs apps internes et un site public ; besoin de SSR et d'un seul langage.
- **Décision** : Next.js (App Router), TypeScript strict, React Server Components par défaut.
- **Conséquences** : composants client uniquement si interaction nécessaire (`"use client"`).

## ADR-002 — Hébergement : Vercel

- **Statut** : accepté (2026-03)
- **Décision** : déploiement sur Vercel ; une *preview* par PR, production sur `main`.
- **Conséquences** : pas de serveur à maintenir ; variables d'environnement gérées dans Vercel.

## ADR-003 — Base de données : Postgres (serverless)

- **Statut** : accepté (2026-04)
- **Décision** : Postgres serverless, une branche de base par environnement de preview.
- **ORM** : Drizzle. Migrations versionnées dans `db/migrations/`.
- **Rejeté** : MongoDB (besoins relationnels forts), SQLite (multi-instances).

## ADR-004 — Backend & services

- **Statut** : accepté (2026-05)
- **Décision** : API dans Next.js (Route Handlers) tant que possible ; services critiques
  (proxy `git-acl`) en **Rust**.
- **Rejeté** : microservices généralisés (trop tôt pour la taille de l'équipe).

## ADR-005 — Conventions

- Monorepo unique, `pnpm` workspaces.
- Lint/format : Biome. Tests : Vitest (unitaires), Playwright (e2e).
- Commits : Conventional Commits (`feat:`, `fix:`, `docs:`…).
- Revue obligatoire (1 approbation) sur `main` ; CI verte requise.

## ADR-006 — IA & agents

- **Statut** : en discussion
- **Proposition** : agents (Claude Code) ont un accès Git filtré par `.permissions`,
  comme les humains ; aucune clé de prod dans les sandboxes.
