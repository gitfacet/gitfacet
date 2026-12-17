# Delta: controle-push

## Purpose

Keep the complete admission, ACL, refusal, branch and read-back contract while changing the write
implementation to native FacetEngine replay and projection.

### Requirement: Latest-H native replay

After the per-repository FIFO lock, the gateway MUST read uncached upstream H, load rules and the
identity at H, check `cmd.old` against the facet tip, replay deterministically onto H, write once
with `--force-with-lease=refs/heads/<B>:<H>`, read back and publish atomic facet metadata. A
pre-unlock revocation fence is mandatory. Runtime Josh and its URLs are removed.

#### Scenario: hidden upstream advance
- **GIVEN** H advances only on a path the caller cannot read
- **WHEN** `cmd.old` equals the caller's facet tip
- **THEN** the push may succeed, preserves hidden H content and emits the deterministic facet tip
