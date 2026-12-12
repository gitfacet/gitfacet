# ADR-011 — Directory of people: readable names in the rules, identity by (`iss`, `sub`)

**Status:** accepted, December 10, 2026; points 2, 4 and 5 replaced by [ADR-012](ADR-012-annuaire-obligatoire-super-admins.md).

## Context

Until now, a person's name in the rules came from their email: `etienne@acme.test` became `etienne`. The email is not a safe identity key:

- it changes (change of name, of domain) and an abandoned address can be reassigned to someone else, who would then inherit the permissions;
- without `ORG_DOMAIN`, `etienne@acme.test` and `etienne@example.test` give the same name.

OpenID Connect, on the contrary, guarantees a `sub` claim in every identity token: unique at the issuer and never reassigned. The real key is the (`iss`, `sub`) pair: the same account has another `sub` at another issuer (Clerk development or production instance, Google…). Some providers even return a different `sub` per OAuth client ("pairwise identifiers"); Clerk and Google do not.

Putting raw `sub` values in the `.permissions` (`"user_3NEw…": admin`) would make them unreadable and impossible to review in a pull request, and a typo there would go unnoticed.

> **Update (ADR-012):** the directory is now required, in `version: 2`, and also names the super-admins (`admin: true`); `.org/admins.yaml` is gone. Points 2, 4 and 5 below are replaced.

## Decision

1. **Rules keep readable names** (`etienne`, `@dev`).
2. **An optional directory, `.org/users.yaml`, links each name to its identity**:

   ```yaml
   version: 1
   users:
     etienne:
       iss: https://clerk.gitfacet.com     # optional: absent, any issuer of the gateway
       sub: user_3NEw3KXA9sHcDcnpr3aBU6AQy2l
       email: etienne@acme.test            # only used as long as sub is absent
   ```

3. **The gateway picks the name as follows** (directory of the latest head seen): declared (`iss`, `sub`) → that name; otherwise an entry without `sub` whose email equals the verified email → that name, with a log line giving the `sub` to add (pending link); otherwise the name computed by the provider. If that computed name is declared for another person: **403**, never their permissions.
4. **With a directory, every name cited by the rules must be in it** (super-admins, groups, `grants`), except `agent-…`. The error is refused at push time: a typo never creates a free name that any account could take.
5. **Without a directory, nothing changes**: the name comes from the email as before. The `dev` provider (E2E suite) has no issuer: its name is taken as is.

## Consequences

- The identity building block now returns `issuer` and the verified email in addition to `person` and `external_subject`.
- Changing identity provider (Clerk development to production, or to Google) amounts to updating `iss` and `sub` in the directory; the rules do not move.
- The first link is made through the verified email (entry without `sub`) or by hand; afterwards only the `sub` counts. The gateway log gives the `sub` to copy.
- The name is read once per request, on the latest head seen (or read from josh if none is yet): a change to the directory applies from the next request.
- On the SaaS side, workspace membership already uses the Clerk `sub` (`ClerkSaasResolver`): the directory aligns the repository rules on the same key.

## Rejected alternatives

- **Raw `sub` values in the `.permissions`**: unreadable, impossible to review, silent typo.
- **Full email as the name**: readable but reassignable, and wrong as soon as a person changes address.
- **Automatic link written by the gateway**: the gateway never writes into the rules repository; the link remains a change reviewed by a super-admin.

## References

- OpenID Connect Core 1.0, §2 (`sub` claim) and §8 (pairwise identifiers)
- [`format-permissions`](../../openspec/specs/format-permissions/spec.md), [`identite`](../../openspec/specs/identite/spec.md)
- [ADR-001](ADR-001-modele-acl.md), [ADR-005](ADR-005-authentification-duale.md), [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) (O1: format of identities in SaaS)
