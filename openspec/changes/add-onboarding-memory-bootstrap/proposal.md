# Proposal

## Why

First-user onboarding needs a safe path from a GitHub repository to a usable memory repository. Workspace administrators also need to bring an existing repository under GitFacet without overwriting its directory or permissions.

## What Changes

- Add an Option A guided empty-repository flow. The administrator creates the repository on GitHub with the existing least-privilege App, grants access when repository selection is `selected`, refreshes the installation, and then uses the same explicit bootstrap confirmation as an existing repository.
- Add existing-repository and zero-commit bootstrap inspection, previews, atomic commits, and a copy-pasteable agent prompt for protected branches or refused writes.
- Preserve comments and unrelated users in `.org/users.yaml`, and create `.permissions` only when it is missing.
- Record safe username and repository-name validation and the template-repository URL helper.

## Non-Goals

- The GitHub App MUST NOT receive `administration: write`.
- GitHub repository creation is not performed by GitFacet. Personal tokens are not stored or sent to the gateway.
- Existing users, administrators, permissions, or unrelated files are never removed by onboarding.
