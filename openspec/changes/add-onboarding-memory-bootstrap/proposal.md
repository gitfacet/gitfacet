# Proposal

## Why

First-user onboarding needs a safe path from a GitHub repository to a usable memory repository. Workspace administrators also need a safe onboarding check for existing repositories without widening repository directory rights.

## What Changes

- Add an Option A guided empty-repository flow. The administrator creates the repository on GitHub with the existing least-privilege App, grants access when repository selection is `selected`, refreshes the installation, and then uses the same explicit bootstrap confirmation as an uninitialized repository.
- Add existing-repository and zero-commit bootstrap inspection, previews, atomic commits for uninitialized repositories, and a copy-pasteable agent prompt for protected branches, refused writes, or repositories that already have a directory.
- Inspect canonical `.org/identities.yaml` (version 3) and legacy `.org/users.yaml` (version 2), reject both files present simultaneously, generate `.org/identities.yaml` (version 3) when no directory exists, and create `.permissions` only when missing.
- Enforce the ADR-001/ADR-013 trust boundary: workspace `org:admin` roles never read, disclose, or mutate an existing repository directory during onboarding (`needs_member` fails closed with `403 forbidden` and surfaces a caller-only agent prompt).
- Record safe username and repository-name validation and the template-repository URL helper.

## Non-Goals

- The GitHub App MUST NOT receive `administration: write`.
- GitHub repository creation is not performed by GitFacet. Personal tokens are not stored or sent to the gateway.
- Existing directories, permissions, or unrelated files are never read into UI previews or overwritten by onboarding.
