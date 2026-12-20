# Main-governed multi-branch support

## Why

Foundation 1 makes projection deterministic across merges and makes a rewritten facet recoverable.
The remaining one-branch restriction leaves feature work without a safe server branch. The former
ADR-016 implementation carried permissions on each branch and was reverted after it allowed stale
membership, hidden branch metadata and policy drift. Foundation 2 needs branches whose content is
independent while their effective policy remains current `main`.

## What changes

- Fetch and materialize a bounded set of heads with `GITACL_MAX_BRANCHES=1000` by default (configurable anti-DoS ceiling, with a pre-creation guard so gateway pushes cannot exceed it).
- Resolve every branch's caller rights, directory and history boundaries from the fresh `main`
  policy snapshot. Reject policy-file edits on non-default branches.
- Advertise and serve only branches with visible content. Hidden-only branches are indistinguishable
  from missing branches across Git, web and MCP reads.
- Preserve shared projected OIDs across `main` and branches before and after a main rewrite.
  Suspend a branch with no visible common anchor until explicitly reconciled (writer push to a new
  branch from a visible `main` commit, plus normal admin gateway delete when still anchored for an
  admin or upstream ref deletion when globally unanchored).
- Define safe creation, fast-forward update, constrained force-with-lease rebase, and deletion
  predicates. Keep one ref command per push and refuse tags.
- Isolate branch materialization failures and extend `gfct sync` to tracked non-default branches.

## Capabilities

### Modified capabilities

- `vue-filtree` — caller-scoped branch visibility and main-governed web and MCP reads.
- `resolution-droits` — one current main policy snapshot for every branch.
- `reference-repository` — bounded all-head synchronization and branch-local readiness isolation.
- `facet-engine` — shared policy-keyed branch checkpoints and rewritten-ancestor survival.
- `controle-push` — branch creation, updates, safe rebases, deletion and policy-file refusal.
- `cli` — tracked branch synchronization after normal updates, rewrites and remote deletion.

## Out of scope

Pull-request records, review comments, filtered pull-request diffs, server-side merge buttons,
merge commits created by the service, CI/CD integrations, tags, external branch protection and
automatic deletion or publication of a suspended branch.
