# Delta: image-deployable

## Purpose

Ship a native Rust Docker Alpine image with persistent local Git repositories and no runtime Josh.

### Requirement: Clean-break image

The image SHALL contain the gateway, `facet-engine`, `gix` and pinned Git helpers. It MUST remove
Josh binaries, pool/lease processes, mirror storage, pinned Josh URLs, `JOSH_*` variables and the
32-pack maintenance ceiling. `/cache` SHALL hold `main.git` and `facets.git` on persistent local
block storage. Processes remain unprivileged and upload-pack settings are hardened.

#### Scenario: image inspection
- **WHEN** the production image is inspected
- **THEN** no runtime Josh component or `JOSH_*` variable exists and native repositories are present
