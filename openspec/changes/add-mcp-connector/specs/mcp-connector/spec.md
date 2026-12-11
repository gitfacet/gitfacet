# Spec Delta

## Purpose

Lets each person connect an MCP client such as claude.ai to a GitFacet workspace and read, search and browse exactly the part of the workspace's repositories that their own `git clone` would show, without being able to change anything.

## ADDED Requirements

### Requirement: One connector address per workspace
The web control plane SHALL serve one MCP endpoint per workspace at `<web public URL>/<workspace slug>/mcp`, using the MCP Streamable HTTP transport. An unknown workspace slug SHALL answer exactly like a workspace the caller is not a member of.

#### Scenario: address of the Acme workspace
- **GIVEN** the web control plane runs at `https://app.gitfacet.test` and a workspace has the slug `acme`
- **WHEN** a person adds `https://app.gitfacet.test/acme/mcp` as a custom connector in Claude
- **THEN** Claude reaches the Acme connector and starts the sign-in flow

#### Scenario: unknown workspace
- **WHEN** a signed-in person calls `https://app.gitfacet.test/nope/mcp`
- **THEN** the answer is the same as for an existing workspace they do not belong to

### Requirement: Sign-in discovery
A request to a connector without a valid bearer token SHALL receive HTTP 401 with a `WWW-Authenticate: Bearer` header whose `resource_metadata` points to the connector's protected-resource metadata (RFC 9728). That metadata SHALL be served without authentication and contain `resource` (the connector address) and `authorization_servers` (the Clerk issuer).

#### Scenario: first call from Claude
- **WHEN** Claude calls `https://app.gitfacet.test/acme/mcp` without a token
- **THEN** it receives HTTP 401 and a `resource_metadata` URL
- **AND** fetching that URL without a token returns `resource` = `https://app.gitfacet.test/acme/mcp` and `authorization_servers` = `[<Clerk issuer>]`

### Requirement: Client registration
The authorization server SHALL let MCP clients register without manual setup by a workspace admin, through Client ID Metadata Documents or dynamic client registration. The consent screen SHALL name the client and the GitFacet application.

#### Scenario: Claude registers itself
- **GIVEN** no OAuth client exists for Claude yet
- **WHEN** a person adds the connector in Claude and signs in
- **THEN** Claude obtains a client identity on its own, the person sees a consent screen naming Claude, and the connection succeeds after they accept

### Requirement: Accepted tokens
The connector SHALL accept only OAuth access tokens issued by the configured Clerk issuer for the GitFacet OAuth application, unexpired and with a valid signature. Clerk session tokens, OIDC identity tokens, GitHub tokens and expired tokens MUST be refused with HTTP 401.

#### Scenario: refused tokens
- **WHEN** a call presents an expired access token, a Clerk browser session token, or the identity token used by `gfct`
- **THEN** each call is refused with HTTP 401

#### Scenario: connector token presented to the gateway
- **GIVEN** a valid connector access token
- **WHEN** it is used as the password of a `git clone` on the gateway
- **THEN** the gateway refuses it with HTTP 401 (`identite` capability)

### Requirement: Workspace membership checked on every call
Every MCP request SHALL check, at the time of the request, that the token's user is a member of the workspace's Clerk organization. A non-member MUST get no data, even with an unexpired token.

#### Scenario: removed from the workspace
- **GIVEN** julien has connected Claude to the Acme connector
- **WHEN** an admin removes julien from the Acme organization at 10:00 and julien's Claude calls `read_file` at 10:01
- **THEN** the call is refused and returns no content

#### Scenario: member of another workspace
- **GIVEN** alice is a member of `globex` but not of `acme`
- **WHEN** her token is used on `https://app.gitfacet.test/acme/mcp`
- **THEN** the call is refused exactly like an unknown workspace

### Requirement: Rights come from the repository
What a tool returns SHALL be computed from `.org/` and the `.permissions` files of the repository, for the caller's directory name, as for a clone through the gateway (`resolution-droits` capability). The caller's role in the workspace MUST NOT grant any read access. A person absent from `.org/users.yaml` SHALL see nothing.

#### Scenario: workspace admin without rights in the repository
- **GIVEN** bob is an admin of the Acme workspace, and no `.permissions` file grants him `finance/`
- **WHEN** his Claude calls `list_files` on the root
- **THEN** `finance/` is not listed

#### Scenario: person absent from the directory
- **GIVEN** carol is a member of the Acme workspace but absent from `.org/users.yaml`
- **WHEN** her Claude calls `whoami`, then `list_files`
- **THEN** `whoami` says she has no access to the repository, and `list_files` returns an empty listing

### Requirement: Repository selection
Every tool except `whoami` SHALL accept an optional `repo` argument (`owner/name`). When the workspace has exactly one enabled repository, `repo` MAY be omitted. A repository that is disabled, not linked to the workspace, or unknown MUST answer the same "repository not found" error.

#### Scenario: single repository
- **GIVEN** Acme has one enabled repository, `acme/company-brain`
- **WHEN** Claude calls `list_files` without `repo`
- **THEN** the listing is that of `acme/company-brain`

#### Scenario: disabled repository
- **GIVEN** `acme/archive` is linked to Acme but disabled
- **WHEN** Claude calls `read_file` with `repo` = `acme/archive`
- **THEN** the answer is "repository not found", the same as for `acme/does-not-exist`

### Requirement: Answers pinned on one commit
Each tool call SHALL read the head `H` of the repository's default branch once, read the rules and the content at that same `H`, and include `H` in its answer. Only the latest head SHALL be served; no tool accepts a commit, branch or tag argument.

#### Scenario: folder closed by the latest commit
- **GIVEN** commit `H2` removes alice's access to `hr/`, on top of `H1` where she had it
- **WHEN** her Claude calls `list_files` after `H2` is on `main`
- **THEN** the answer reports `H2` and does not list `hr/`

### Requirement: Read-only
No connector tool SHALL create, change or delete anything in the repository, on GitHub, or in the control plane's data. Every tool SHALL be declared to MCP clients as read-only.

#### Scenario: tool annotations
- **WHEN** Claude lists the connector's tools
- **THEN** each of `whoami`, `list_files`, `read_file`, `search` and `explain_access` carries the read-only annotation, and no other tool is listed

### Requirement: Hidden paths answer like missing paths
For any path the caller cannot read, every tool SHALL answer exactly as it does for a path that does not exist: same error, same wording, and no count, size, snippet or timing difference that depends on hidden content.

#### Scenario: reading a hidden file
- **GIVEN** `finance/plan.md` exists and alice cannot read it
- **WHEN** her Claude calls `read_file` on `finance/plan.md`, then on `finance/nothing.md`
- **THEN** both calls return the same "not found" error

#### Scenario: listing totals
- **GIVEN** `projects/` holds three visible folders and one hidden folder for alice
- **WHEN** her Claude calls `list_files` on `projects/`
- **THEN** three entries are returned and no total, size or marker reveals a fourth

### Requirement: Tool whoami
`whoami` SHALL return the workspace name and slug, the caller's directory name and groups for each enabled repository (or "no access" when absent from `.org/users.yaml`), the enabled repositories, and the commit `H` read for each.

#### Scenario: alice asks who she is
- **WHEN** alice's Claude calls `whoami` on the Acme connector
- **THEN** the answer names the Acme workspace, `acme/company-brain`, her directory name `alice`, her groups, and the commit read

### Requirement: Tool list_files
`list_files` SHALL take `path` (default: repository root) and `depth` (default 2, at most 5), and return the visible folders and files under `path` with each file's size. A `path` that is hidden or missing SHALL return "not found".

#### Scenario: listing the root
- **WHEN** alice's Claude calls `list_files` with no arguments
- **THEN** it receives the visible entries down to two levels, folders and files separated, with file sizes

### Requirement: Tool read_file
`read_file` SHALL take `path`, an optional `start_line` (default 1) and `max_lines` (default and maximum 2,000), and return that range of the file's text, the file's total line count and `H`. Files larger than 512 KiB and binary files SHALL return their size and a note instead of content.

#### Scenario: paging through a long file
- **GIVEN** `handbook/policies.md` is visible to alice and has 5,000 lines
- **WHEN** her Claude calls `read_file` with `start_line` = 2001
- **THEN** it receives lines 2001 to 4000 and the total of 5,000 lines

#### Scenario: binary file
- **WHEN** her Claude calls `read_file` on a visible `brand/logo.png`
- **THEN** it receives the file size and a note that the file is binary, without content

### Requirement: Tool search
`search` SHALL take `query`, an optional `path` prefix and an optional `regex` flag, and return at most 50 matches as path, line number and a snippet of at most 200 characters, searching only text files the caller can read at `H`. It MUST NOT use any search service that ignores GitFacet rights.

#### Scenario: match in a hidden folder
- **GIVEN** the word `acquisition` appears in visible `strategy/notes.md` and in hidden `board/minutes.md`
- **WHEN** alice's Claude searches for `acquisition`
- **THEN** only `strategy/notes.md` matches, and nothing in the answer depends on `board/minutes.md`

#### Scenario: too many matches
- **WHEN** a query matches 300 lines in visible files
- **THEN** 50 matches are returned with an indication that results were truncated

### Requirement: Tool explain_access
`explain_access` SHALL take `path` and, for a path the caller can read, return their role on it (`read`, `write` or `admin`) and the `.permissions` file and line that grant it, when that file is visible to the caller. For a hidden or missing path it SHALL return "not found".

#### Scenario: access through a group
- **GIVEN** `sales/.permissions` line 3 grants `read` to `@sales`, and alice is in `@sales`
- **WHEN** her Claude calls `explain_access` on `sales/pipeline.md`
- **THEN** it answers `read`, granted by `sales/.permissions` line 3 through `@sales`

### Requirement: Source unavailable
When the repository cannot be read (GitHub unreachable, token issue), a tool SHALL return an "unavailable, try again" error and MUST NOT return an empty or partial view.

#### Scenario: GitHub down
- **WHEN** GitHub answers 503 during a `list_files` call
- **THEN** the tool returns "unavailable, try again", not an empty listing

### Requirement: Call log
Each tool call SHALL produce one server log line with the time, user identifier, workspace, repository, tool, requested path or query, commit `H` and outcome. File contents and snippets MUST NOT be logged.

#### Scenario: a read is logged
- **WHEN** alice's Claude reads `handbook/policies.md`
- **THEN** one log line records alice, Acme, `acme/company-brain`, `read_file`, the path, `H` and "ok", without the file's text
