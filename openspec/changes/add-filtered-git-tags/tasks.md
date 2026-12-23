# Tasks

## 1. Engine

- [x] 1.1 List upstream tags with their peeled commit and fetch annotated objects by id.
- [x] 1.2 Decide visibility. Test hidden, unattached, file and folder targets, and merges.
- [x] 1.3 Rewrite annotated tags. Test determinism, PGP and SSH signatures, tagger and message.
- [x] 1.4 Keep shared mappings when another branch is projected.

## 2. Gateway

- [x] 2.1 Advertise visible tags and their peeled commit. Serve their objects, refuse all others alike.
- [x] 2.2 Accept creation, move and deletion under the documented rights, lease and content rules.
- [x] 2.3 Add `GITACL_MAX_TAGS`.
- [x] 2.4 Add `POST /internal/facet/tags` and classify the route.
- [x] 2.5 Update the tests that expected tags to be refused. Keep `refs/notes/*` refused.
- [x] 2.6 Record the authenticated identity as tagger (Q-67) and each tag push in the audit event.

## 3. Web, MCP and CLI

- [x] 3.1 Add the web route, its manifest entry, and a test for a member without rights.
- [x] 3.2 Add the MCP tool `list_tags`.
- [x] 3.3 Add `gfct tag list`.

## 4. End-to-end

- [x] 4.1 Update the scripts and documents that expected tags to be hidden or refused.
- [ ] 4.2 Run the Docker scenarios L12, M15, M17, M25, M28, X07 and 05, and the live scenario L2c.
