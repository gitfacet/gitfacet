# ADR-023 — Deterministic projection of upstream merges and safe recovery of rewritten facets

## Status

Proposed, December 19, 2026. Foundation 1 extends [ADR-021](ADR-021-materialized-facets-engine.md).
The default-branch-only restriction in the **Status** of [ADR-016](ADR-016-multi-branch.md)
remains in force. Its historical branch-carried permissions model stays superseded.

## Context

A branch forks before a grant, changes a restricted file and merges after the grant. At the
merge, the reader may see the resolved file. Following the second parent must never expose
its earlier versions. Refusing every such merge makes legitimate imported histories unusable.
The native engine already projects multiple parents, but the ACL loader can refuse the view
or stop looking for moves at a merge. The policy history and content graph need one contract.

A revoke creates the opposite problem. Removing earlier versions can replace the reader's
entire commit graph. Git can download the replacement but cannot distinguish unpushed work
from obsolete remote commits using the new tip alone. Replaying everything missing upstream
could publish old content. Discarding everything could destroy the only copy of local work.

## Decision

1. **One policy authority.** For a verified default head H, derive the caller's continuous
   read periods and retained exact moves on its first-parent timeline. Use real parent
   edges to prove adoption and retention floors. A side policy edit can affect rights only
   in the resolved main tree. Assign each source commit the latest boundary reachable by
   following any parent, including the commit itself. Filter the actual resolved tree there.
   Revoke and re-grant remove earlier intervals on every lineage.
2. **One projection function.** Process parents before children, preserve source parent order,
   deduplicate projected OIDs and remove strict ancestors. Collapse an unchanged single-parent
   result, retain joins of independent visible histories even for equal trees, and never
   splice an excluded prefix. Use the same canonical writer for cold and incremental builds.
   Each reused parent needs its own proven period and mapping. Rebuild on uncertainty and
   refuse service if the proof exceeds budget.
3. **Separate merge authority from client writes.** Project full upstream merges, including
   imports and future server-resolved merges. Keep receive-pack linear, default-branch-only
   and conditional on the fresh view. A filtered merge cannot establish either full parent
   or prove an exact push round trip across hidden changes. No change to host write protection.
4. **Detect rewrites with Git ancestry.** The current authorized tip is the only version
   signal a client needs. Keep the same stale-push response for all causes. Add a read-only,
   authenticated replay check using exact rights on visible files. For additions and
   rename destinations, use only the nearest visible directory's rights and readers.
   A hidden destination and an absent one yield the same answer. Push authorization
   still checks the full upstream tree.
5. **Recover with local evidence.** `gfct sync` snapshots the old tracking tip, verifies
   reflog evidence when necessary, and protects the original history before changing it.
   Replay only proven local commits in isolation. If a commit cannot be safely carried
   forward, quarantine the complete series and pause before replacing the branch. A stable
   JSON result tells an agent when to stop. Never automatically push, discard, or purge.
6. **Preserve shared history.** A future branch uses the very same H, principal, periods
   and projection for every shared source vertex. A retained visible fork therefore has the
   same rewritten OID on both sides. If the whole common prefix disappears, withhold an
   ungrounded branch until it is re-anchored. Never synthesize a shared commit or restore
   revoked history to create a merge base.

## Consequences

- P-04 becomes supported for authoritative histories. P-26 still refuses client merges and
  non-fast-forwards. P-05 applies to exact bytes, including mapping collisions. P-49 excludes
  pre-adoption history even for administrators and second parents.
- P-29 preserves existing OIDs on pure grants. P-30 and P-38 can require an expensive rebuild
  and a fetch approaching a fresh clone. Existing freshness fences protect the whole interval.
- The target P-32 guarantee is automatic alignment for proven safe cases and durable,
  actionable recovery for the rest. Quarantine deliberately retains old objects. No server
  can erase a device. Historical message text, arbitrary copies, timing and existing write
  side channels retain their documented limits. Product claims change only after verification.
- Foundation 2 can add branches with main-defined rights (P-33), followed by filtered pull
  requests and then generic CI/CD. None of those features, hosting integrations or automation
  services is required for this decision.

## Rejected alternatives

- **Use the merge's rights for both parents, commit dates, or traversal order.** Each can
  expose pre-grant versions. Side-carried permissions can also defeat a subsequent revoke.
- **Flatten merges or reject every cut.** Flattening loses visible forks and merge bases.
  Rejection makes unrelated legitimate grants break reads.
- **Guess missing mappings or trust a warm namespace.** A single wrong period or parent
  contaminates the entire descendant graph. Cold reconstruction is the reference result.
- **Publish a policy epoch or a per-path denial report.** These disclose changes that may
  have no visible effect. The authorized graph already carries the relevant transition.
- **Reset, rebase against the new tip alone, or skip conflicts.** These procedures can lose
  work, resurrect obsolete history or split an atomic edit without consent.

## References

- [Proposal](../../openspec/changes/add-dag-merges-and-rewrite-recovery/proposal.md)
  and [algorithm, proof, protocol and code references](../../openspec/changes/add-dag-merges-and-rewrite-recovery/design.md)
- [Hard problems](../../blueprint/hard-problems.md) and [current Cloud guarantees](../../blueprint/gitfacet-cloud.md)
- [Push control](ADR-002-controle-push.md), [authentication](ADR-005-authentification-duale.md)
  and [tenant isolation](ADR-007-pipeline-multi-locataire.md)
