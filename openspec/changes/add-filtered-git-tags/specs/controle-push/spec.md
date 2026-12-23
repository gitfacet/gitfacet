# Spec Delta

## MODIFIED Requirements

### Requirement: Branch namespace and command cardinality
A receive-pack request SHALL contain exactly one valid `refs/heads/<branch>` or `refs/tags/<tag>` command under the current `main` policy. Other namespaces and multi-ref pushes MUST be refused with `Code::Branch` before any upstream write.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> A receive-pack request SHALL contain exactly one ref command named `refs/heads/<branch>`, or `refs/tags/<tag>` under "Tag creation" and "Tag move and deletion", and passing Git refname rules under the current `main` policy. The configured default branch (normally `refs/heads/main`) is fast-forward-only and cannot be deleted or force-pushed. A non-default branch may be created from an existing visible facet tip with a zero expected-old lease and a non-empty linear checked range (after caller authorization and source validation under the write lock, refused with `Code::Branch` and a fixed redacted message when the upstream head snapshot already has `>= GITACL_MAX_BRANCHES` total heads, while updates and deletions remain operational at the ceiling), fast-forwarded from the caller's current facet tip, safely rewritten via `--force-with-lease` under the complete safe rewrite predicate, or deleted under a fresh exact lease by a repository `admin` or by a caller with `write`/`admin` under fresh `main` over a non-empty union of paths touched across `anchor..branch_tip`. Every other namespace, such as `refs/notes/*`, and multi-ref pushes such as `git push --all` or `git push --tags` with several tags MUST be refused with `Code::Branch` and a fixed English hint before any upstream write. Hidden-only, suspended (for the caller), absent and unauthorized branches share an opaque refusal and reveal no branch state; create-only name collisions and the post-authorization repository head ceiling are the documented fixed redacted signals and reveal no hidden branch name, OID, path, identity or policy detail.

#### Scenario: other namespace and multi-ref push refused
- **WHEN** a client pushes `refs/notes/commits`, or sends two branch or tag commands in one request
- **THEN** the gateway returns `Code::Branch` and does not change any upstream ref

#### Scenario: non-default reference update is checked under main
- **GIVEN** bob has a visible `feature/x` facet and the fresh `main` policy grants him write access to its changed paths
- **WHEN** bob updates exactly `refs/heads/feature/x`
- **THEN** the gateway checks the range under the current `main` policy, performs one conditional branch write, and leaves `main` unchanged

#### Scenario: non-default branch creation and deletion use safety predicates
- **GIVEN** a caller creates a branch from an existing visible facet tip or deletes an existing branch
- **WHEN** the command satisfies the source, exact-lease, visibility, authorization and complete-linear-range predicates
- **THEN** the gateway accepts the operation without changing any other branch; otherwise it returns an opaque refusal and leaves upstream unchanged

#### Scenario: branch creation at ceiling refused while updates and deletions stay operational
- **GIVEN** the upstream head snapshot already has `GITACL_MAX_BRANCHES` total heads (default `1000`)
- **WHEN** a caller attempts to create a new branch through the gateway
- **THEN** the gateway refuses creation with `Code::Branch` before any upstream write, while updates and deletions on existing visible branches remain operational

#### Scenario: hidden branch collision
- **GIVEN** a hidden branch already uses `feature/x`
- **WHEN** a caller tries to create `feature/x`
- **THEN** the fixed create refusal contains no hidden branch OID, path, identity or policy detail

## ADDED Requirements

### Requirement: Tag creation
The gateway SHALL accept a new tag only if its target is a facet commit whose tag would be visible to the caller, and the caller is a repository admin or has `write` or `admin` under the current `main` policy on every path changed by the corresponding upstream commit. An unknown target, a hidden target and missing rights MUST get the same refusal. The name MUST follow `git check-ref-format`. A used name and the `GITACL_MAX_TAGS` ceiling MUST be reported only to a caller who passed these checks.

#### Scenario: writer tags a visible commit
- **GIVEN** bob writes in `dev/` and a commit on `main` only changed `dev/notes.md`
- **WHEN** bob pushes an annotated tag on it
- **THEN** the upstream tag points at the upstream commit, with bob's recorded identity as tagger, his date and his message, and if his Git configuration already carries that identity his next fetch returns the exact tag he pushed

#### Scenario: commit that also changed a folder the caller cannot write
- **GIVEN** a commit visible to bob changed `dev/notes.md` and `rh/direction/grille.md`
- **WHEN** bob tags it, then tags a commit id that does not exist
- **THEN** both pushes get the same refusal, which names no path, and no upstream ref changes

#### Scenario: name used by a hidden tag
- **GIVEN** a tag hidden from bob is named `v9`
- **WHEN** bob creates `v9` on a commit he may tag
- **THEN** the push is refused with `this tag name cannot be used` and nothing else about that tag

### Requirement: Tag move and deletion
Only a repository admin SHALL move or delete a tag. The old value sent by the client MUST equal the tag currently shown to that admin, and the upstream write MUST use the exact upstream value as its lease. Anyone else MUST get a fixed refusal decided before the tag is looked up.

#### Scenario: writer tries to move or delete a tag
- **WHEN** bob, who is not a repository admin, force-pushes or deletes an existing tag, then one that does not exist
- **THEN** both attempts get the same refusal and no upstream ref changes

#### Scenario: administrator with a stale value
- **GIVEN** the tag moved upstream since the admin's last fetch
- **WHEN** the admin deletes it with the old value
- **THEN** the push is refused with an instruction to run `git fetch --tags`

### Requirement: Tag push content
A tag push SHALL carry at most the tag object. The gateway MUST refuse a pack with any other object, a tag object that does not directly target a commit, has a name different from its ref, an invalid tagger, or a message over 64 KiB. It MUST NOT forward a client object upstream. If the tag was signed, it SHALL remove the signature and warn the client.

The gateway SHALL write the authenticated identity as tagger, in the form defined by "Author and committer set by the gateway", and keep the timestamp and timezone sent by the client. When this changes the tag, the push SHALL succeed with a warning that gives the recorded identity and the command that replaces the local tag. A tag that is already upstream MUST keep its tagger.

#### Scenario: declared tagger different
- **WHEN** bob pushes an annotated tag `v1` whose declared tagger is "Carole Petit"
- **THEN** the upstream tag and every view of it name bob as tagger with the date and message he sent, and `git push` displays the recorded identity and `git fetch --force origin tag v1`

#### Scenario: tag on an unpublished commit
- **GIVEN** bob has a local commit that is on no visible branch
- **WHEN** he pushes a tag on it
- **THEN** the push is refused with `format`, and neither the commit nor the tag exists upstream
