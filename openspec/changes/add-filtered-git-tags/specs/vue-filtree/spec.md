# Spec Delta

## MODIFIED Requirements

### Requirement: Branch refs only (refs/heads/*)
The gateway SHALL advertise only caller-visible head facets under `refs/heads/*` and caller-visible tags under `refs/tags/*`. Metadata, hidden-only branches and hidden tags MUST remain invisible.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> The gateway SHALL build its reference list from caller-visible `refs/heads/<branch>` facets evaluated under the configured default `refs/heads/<default_branch>` policy authority. It SHALL emit `HEAD` with `symref=HEAD:refs/heads/<default_branch>` only when the default branch is visible, followed by each visible branch line, then each tag allowed by "Tag visibility". Metadata and every other reference MUST remain invisible and impossible to request. A hidden-only or suspended branch name MUST be indistinguishable from a missing branch.

#### Scenario: visible branch advertisement
- **GIVEN** the upstream contains `main`, visible `feat/x`, hidden-only `secret`, and tag `v1` on a commit whose changes are all hidden from bob
- **WHEN** bob runs `git ls-remote https://git.acme.test/company-brain.git`
- **THEN** the output contains `main` and `feat/x` only when their projected views contain visible content, `HEAD` only when `main` is visible, and no tag

#### Scenario: hidden branch name is not advertised
- **GIVEN** `secret` exists upstream but bob has no listed identity or read view at its head
- **WHEN** bob runs `git ls-remote`
- **THEN** `secret` is absent and no response reveals its OID or history

## ADDED Requirements

### Requirement: Tag visibility
The gateway SHALL show a tag to a caller only if, under the current `main` policy, the tag finally points at a commit that is reachable from a branch visible to the caller, that commit projects to a facet commit with at least one visible file, that facet commit differs from the facet commit of its first parent, and it is reachable from an advertised facet tip. Any other tag MUST be indistinguishable from a tag that does not exist, in Git, web and MCP answers.

#### Scenario: tag on a visible commit
- **GIVEN** the upstream tag `v1` points at a commit on `main` that changed `dev/notes.md`
- **WHEN** bob, who reads `dev/`, runs `git ls-remote`
- **THEN** the output contains `refs/tags/v1` with an id of bob's own view

#### Scenario: tag on a hidden, unattached or non-commit object
- **GIVEN** upstream tags point at a commit that only changed `rh/direction/`, at a commit no branch reaches, at a file and at a folder
- **WHEN** bob, who cannot read `rh/direction/`, lists the refs, then requests each upstream id directly
- **THEN** none of the tags is listed, and each request gets the refusal of an unknown id

#### Scenario: revocation
- **GIVEN** bob sees `v1`, whose commit only changed `dev/`
- **WHEN** an administrator removes bob's access to `dev/` on `main`
- **THEN** `v1` is absent from bob's next listing and can no longer be fetched

### Requirement: Tag projection
A lightweight tag SHALL point at the facet commit. An annotated tag SHALL be served as a tag object built only from the facet commit, the ref name, the original tagger and the original message without its signature. The same inputs MUST give the same object id. A message over 64 KiB MUST hide the tag. The advertisement SHALL include the peeled `^{}` line of annotated tags.

#### Scenario: signed annotated tag
- **GIVEN** `v2` is an annotated tag signed with PGP or SSH
- **WHEN** two people with the same view fetch it
- **THEN** both receive the same object, with the original tagger and message, no signature, and no upstream commit id

### Requirement: Tag limit
The gateway SHALL serve no tag when the upstream lists more than `GITACL_MAX_TAGS` tags (default `5000`), log an alert, and keep serving branches.

#### Scenario: limit exceeded upstream
- **WHEN** the upstream has 5001 tags and bob clones
- **THEN** the clone succeeds with branches and no tag, and the gateway logs a tag ceiling alert

### Requirement: Tag reads outside Git
The gateway SHALL expose a caller's visible tags through the signed endpoint `POST /internal/facet/tags`. The web route and the MCP tool `list_tags` MUST resolve the caller on the server and use only this endpoint, never the upstream host. The web answer MUST be `no-store`.

#### Scenario: member without rights
- **GIVEN** a workspace member is not listed in the repository
- **WHEN** they call the web route or `list_tags` for it
- **THEN** they get the answer for a repository that does not exist
