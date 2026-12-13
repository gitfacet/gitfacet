# Tasks

- [x] Add strict username and repository-name validation and collision handling.
- [x] Add Rust-parity YAML-AST directory validation, canonical `.org/identities.yaml` (version 3) planning, legacy `.org/users.yaml` (version 2) recognition, and self-validation.
- [x] Enforce fail-closed ADR-001/ADR-013 directory isolation (`needs_member` refuses direct commits with 403 and emits a caller-only agent prompt without directory leaks).
- [x] Add atomic multi-file commits and zero-commit seeding for uninitialized repositories.
- [x] Add existing-repository bootstrap API with ownership, origin, admin, confirmation, and CAS checks.
- [x] Add guided least-privilege empty-memory UI and agent prompt fallback.
- [x] Add template URL helper and onboarding preview.
- [x] Add change and canonical OpenSpec specifications.
- [x] Run tests, typecheck, build, manifest checks, and verify a clean committed worktree.
