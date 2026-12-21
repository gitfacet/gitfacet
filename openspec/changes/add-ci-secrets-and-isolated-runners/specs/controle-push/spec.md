# Spec Delta

## ADDED Requirements

### Requirement: Main-governed CI policy files

The only recognized workflow paths are `.gitfacet/ci.yaml` and `<dir>/.gitfacet/ci.yaml` outside `.org/`. Case variants, symlinks and files over 64 KiB MUST be refused with code `format`. Workflow authority comes only from `main`. Creating, editing or deleting one on `main` requires an effective human `admin` on its containing folder. A side-branch copy is ordinary content.

#### Scenario: workflow owned by a folder administrator

- **GIVEN** Carole is a human `admin` on `app/`
- **WHEN** she creates `app/.gitfacet/ci.yaml` on `main`
- **THEN** the push passes path authorization and strict workflow validation

#### Scenario: ordinary writer cannot install a workflow

- **GIVEN** Bob has `write` but not `admin` on `app/`
- **WHEN** he creates, edits or deletes `app/.gitfacet/ci.yaml` on `main`
- **THEN** the push is refused with the generic unauthorized response

#### Scenario: side-branch workflow has no authority

- **WHEN** Bob edits `app/.gitfacet/ci.yaml` on a non-default branch
- **THEN** the file is treated as ordinary branch content and cannot alter the workflow used by CI

### Requirement: Secret-source workflow ownership

A job with `secrets_from` MUST name an isolated folder on `main` with non-empty `secrets.ci`. Creating or changing that job, including `run`, `as`, `on`, `paths` or `secrets_from`, requires a human `admin` on the secret folder. Hidden or missing targets return generic `non-autorise` without existence or administrator disclosure.

#### Scenario: application administrator cannot select a hidden secret folder

- **GIVEN** Carole administers `app/` and Alice administers hidden `app/prod/`
- **WHEN** Carole edits a job in `app/.gitfacet/ci.yaml` to set `secrets_from: app/prod`
- **THEN** the push is refused with generic `non-autorise` and does not reveal `app/prod`

#### Scenario: secret-folder administrator may update the reference

- **GIVEN** Alice is a human `admin` on both `app/` and `app/prod/`
- **WHEN** she changes the job's commands or `secrets_from: app/prod` on `main`
- **THEN** the push may proceed after strict workflow validation

#### Scenario: invalid or hidden source is opaque

- **WHEN** a job references a missing, inherited, public, or unauthorized secret folder
- **THEN** the pusher receives generic `non-autorise` with no existence, name or administrator leak
