# ADR-019 — Repository admins come from the root `.permissions`

## Status

Accepted, December 16, 2026. Replaces point 1 of [ADR-012](ADR-012-annuaire-obligatoire-super-admins.md)
(a super-admin is an entry with `admin: true`) and the "at least one `admin: true`" rule of its
point 2.

## Context

A "super-admin" was a directory entry with `admin: true` in `.org/identities.yaml` (or the legacy
`.org/users.yaml`). It overrode every folder, `inherit: false` included, and was the only way to
change `.org/`. This mixed two jobs in the directory, which otherwise only says who people are, and
it was confusing in practice:

- "Add yourself" gave the caller `admin` on the root folder in `.permissions` but no `admin: true`.
  The caller could read and write almost everything, yet could not add a colleague, and nothing on
  screen said why.
- The web app showed three different "admins": the workspace seat, the directory flag, and the
  `admin` role on a folder.
- A folder closed with `inherit: false` was never private from the super-admins, which is not what
  "only the people listed here" says.

## Decision

1. **The repository admins are the people granted `admin` in the root `.permissions`**, by name,
   through a group, or through `@all`. A service account is never one. Only they change `.org/`.
2. **They get no other special right.** Their role comes from the resolution algorithm like
   everyone's: `admin` from the root down, until a folder with `inherit: false` that doesn't grant
   them.
3. **`admin` in the directory is accepted and ignored.** Old directories stay valid; the app no
   longer writes the key.
4. **At least one repository admin.** A push that changes the root `.permissions` or `.org/` and
   leaves no repository admin is refused (`format`).
5. **`inherit` is written out below the root.** A pushed folder `.permissions` without `inherit` is
   refused; only the root file, which has nothing to inherit from, may leave it out. On read, a
   missing `inherit` still means `true`, so existing repositories keep working.
6. **A folder that doesn't inherit names its own admin.** A pushed `.permissions` with
   `inherit: false` and no `admin` grant is refused: nobody else could ever change it.

## Consequences

- One place says who can do what: `.permissions`. The directory only says who people are.
- Repository admins no longer see inside closed folders that don't grant them. Their Git views and
  the web app hide those folders like for anyone else.
- **Migration.** A repository whose admins were marked only by `admin: true` has no repository admin
  after this change, and nobody can fix `.org/` or the root rules through the gateway. Before
  deploying, each served repository must grant `admin` in its root `.permissions` to its current
  super-admins. Otherwise the fix is the direct-write procedure on GitHub (`image-deployable`).
- Rewriting a branch's history (force push on a non-default branch) needs a view of the whole tree,
  since the rewrite is replayed onto upstream commits. A repository admin who doesn't see some closed
  folder is refused with a clear message and pushes the change as a new commit instead.
- An existing closed folder without an admin of its own keeps working, but can only be given one
  by a direct write on GitHub.
- The check of point 4 runs on every commit of a push, so a push can't pass through a state with no
  repository admin even if a later commit restores one.

## Rejected alternatives

- **Workspace Admin seat as repository admin.** Breaks the rule that rights inside a repository come
  only from the repository, and the gateway can't check a workspace seat from Git alone.
- **Root admins keep overriding `inherit: false`.** Keeps a hidden exception in the resolution
  algorithm; a closed folder would still not be private.
- **Missing `inherit` means `false`.** Would close every existing folder that relies on the default.
  Requiring the key on write gets the same clarity without changing what existing files mean.

## References

- `server/crates/acl/src/resolve.rs` (`root_admins`), `server/crates/acl/src/push_policy.rs`
  (`NO_ADMIN`, `NO_INHERIT`, `NO_LOCAL_ADMIN`)
- `web/lib/acl.ts` (`rootAdmins`), `web/lib/identities-save.ts`, `web/lib/permissions-save.ts`
- Specifications: `format-permissions`, `resolution-droits`, `onboarding-memory-bootstrap`,
  `image-deployable`
