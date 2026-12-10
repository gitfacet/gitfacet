# ADR-012: One required directory, `.org/users.yaml`, also names the super-admins

See [ADR-013](ADR-013-strict-member-directory.md) for the strict closed member allowlist and optional OIDC organization filters.

- **Status:** Accepted
- **Date:** December 10, 2026
- **Replaces:** points 2, 4 and 5 of [ADR-011](ADR-011-annuaire-identites-oidc.md) (optional directory), and the
  `.org/admins.yaml` file of [ADR-001](ADR-001-modele-acl.md)

## Context

Two files described people: `.org/admins.yaml` listed the super-admins by name, and the optional
`.org/users.yaml` (ADR-011) bound names to sign-in identities. A super-admin therefore lived in two
places, a typo in `admins.yaml` went undetected when there was no directory (`etiene` is a valid
name), and without a directory any account whose derived name matched a name in the rules took its
rights.

## Decision

1. **`.org/admins.yaml` is removed.** A super-admin is an entry of `.org/users.yaml` with
   `admin: true`.
2. **`.org/users.yaml` is required**, in format `version: 2`:

   ```yaml
   version: 2
   users:
     etienne:
       admin: true                         # optional, default false
       iss: https://clerk.gitfacet.com     # optional: absent, any issuer the gateway accepts
       sub: user_3NEw3KXA9sHcDcnpr3aBU6AQy2l
       email: etienne@acme.test            # only used while sub is absent
   ```

   Entry keys: `admin`, `iss`, `sub`, `email`; at least `sub` or `email`. At least one entry has
   `admin: true`.
3. **Every name cited by the rules (groups, `grants`) must be declared**, `agent-…` excepted. This
   check now always runs.
4. **Reading:** a state of the rules without `.org/users.yaml`, or with a `version` other than `2`,
   is invalid (fail closed: HTTP 503, like any invalid rights file). A leftover `.org/admins.yaml`
   grants nothing.
5. **Pushing:** deleting `.org/users.yaml`, leaving it without an `admin: true` entry, or adding or
   changing `.org/admins.yaml` is refused with the code `format`. Deleting `.org/admins.yaml` is
   accepted.

## Consequences

- Name resolution (ADR-011, point 3) is unchanged; only the "no directory" branch is gone. The
  `dev` provider (no issuer) still uses the name as given.
- Migration of an existing repository, done once on the upstream (the gateway refuses the old
  format): write `.org/users.yaml` in `version: 2` with every person cited by the rules, set
  `admin: true` on the former `admins.yaml` entries, and delete `.org/admins.yaml`, in a single
  commit.
- The web explorer reads the super-admins from `.org/users.yaml`.
