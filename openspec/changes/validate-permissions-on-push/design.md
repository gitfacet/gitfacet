# Design

## ACL and gateway policy

`acl::parse` owns the 65,536-byte limit and recognizes exact policy paths. `Acl::scope_admins` resolves group, `@all`, and direct grants to declared human users. Push validation uses the base ACL for visibility decisions, excludes unauthorized files from simulated rights, handles legacy group deletions, and records every `Acl::from_files` failure. Closed folders retain an effective human administrator across permission and organization edits, with hidden-folder messages reduced to generic text.

## Read-time safety

The facet engine checks tree entry modes and object headers before loading recognized policy blobs and reports symlinks, submodules, oversized, or non-UTF-8 content as `InvalidPolicyFile`. `AclStore` maps invalid head state to `RulesError::Invalid`; invalid historical states are cached as absent under rule D12 so history remains available without serving a bad policy.

## Shared validation

`acl::validate_tree` accepts file metadata and optional UTF-8 text without I/O. Strict mode applies push-format path, syntax, cross-file, administrator, and filter-compilation rules. Read-compat mode validates the format accepted at gateway head while retaining size, encoding, cross-file, and compilation checks. Issues are sanitized, sorted, and deduplicated.

## CLI collection

`gfct validate` canonicalizes the requested directory. In a Git worktree it uses `git ls-files` for tracked and non-ignored files and the index stage to identify submodules. In a plain directory it walks deterministically without following symlinks. Human output goes to the appropriate stream and JSON includes the complete validation report. Operational failures return a CLI error, while policy failures return exit status 1.

## Packaging

The ACL crate uses standalone edition and license values so the CLI can depend on it directly. The release workflow mounts the ACL source into the musl build container. No policy logic is duplicated between the gateway and CLI.
