# Validate permissions on push

## Why

Policy files are security-sensitive state. The gateway must reject malformed or incomplete states without exposing folders a caller cannot read, and operators need a way to check a repository before pushing it.

## What Changes

The ACL parser shares one size limit and effective-human-admin calculation across read and push paths. Push validation becomes fail-closed for every cross-file error and preserves administrators of closed folders. Head reads reject oversized and non-UTF-8 policy blobs while historical invalid states remain unavailable under rule D12. A pure tree validator and the `gfct validate` command provide the same checks locally.

## Capabilities

### Modified Capabilities

- `format-permissions`
- `controle-push`
- `cli`

## Impact

The ACL, core, facet-engine, and CLI crates gain validation APIs, typed invalid-policy handling, and regression tests. The CLI packages the ACL crate as a path dependency, including the musl release container. Existing read compatibility remains available through `--read-compat` and gateway history handling.
