# controle-push changes

### Requirement: Cross-file validation fails closed
Every `Acl::from_files` error SHALL produce a push refusal unless the same change was already refused. Deleting a legacy `.org/groups/<name>.yml` that remains referenced SHALL be refused. Messages for hidden folders SHALL omit the hidden folder name.

#### Scenario: referenced legacy group deletion
- **GIVEN** a permission file references a legacy `.yml` group
- **WHEN** that group file is deleted
- **THEN** the push is refused with a format issue on an appropriate changed path

### Requirement: Unauthorized policy changes do not leak state
Unauthorized `.permissions` and `.org/` changes SHALL not be inserted into simulated rights and SHALL produce only an unauthorized refusal for the pushed path.

#### Scenario: unauthorized malformed policy
- **GIVEN** a caller cannot write a folder or organization file
- **WHEN** the caller pushes undefined users or service-account grants there
- **THEN** the result contains only the unauthorized refusal and no directory or service-account details

### Requirement: Organization edits preserve closed-folder administrators
An organization edit that removes the last effective human administrator from a previously administered closed folder SHALL be refused. A visible folder may be named, while a hidden folder SHALL use a generic explanation. Atomic handoff edits remain valid.

#### Scenario: group emptied for a closed folder
- **GIVEN** a closed folder had an effective admin through a group
- **WHEN** that group is emptied without a handoff
- **THEN** the organization change is refused without exposing hidden folder names
