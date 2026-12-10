## MODIFIED Requirements

### Requirement: No durable state
The OSS image (`dist/Dockerfile`) MUST NOT use a database, a persistent volume or an external cache. It SHALL only write to the temporary folder, whose loss on restart has no functional consequence, and several instances SHALL be able to serve at the same time. Without a volume (Railway by default), this folder is lost on every restart: the next first clone rebuilds the josh cache.

The SaaS image (`dist/Dockerfile.saas`) is an exception: it keeps the josh cache of each workspace on a volume mounted on `/cache/josh`, and the `web` control plane keeps its data in Postgres. The volume MUST remain a cache: its loss SHALL have no functional consequence (the first clone of each workspace rebuilds it), and no token or secret MUST NOT be written to it. As a volume cannot be shared, the `gateway` service SHALL run as a single instance.

#### Scenario: operations spread over two instances
- **GIVEN** two fresh instances of the OSS image behind the same address
- **WHEN** bob clones on the first one then runs `git fetch` on the second one
- **THEN** the fetch receives no commit and `origin/main` keeps the same identifier

#### Scenario: first clone after an empty start (11)
- **GIVEN** an instance that has just started with an empty temporary folder
- **WHEN** alice clones
- **THEN** the clone succeeds without any other action

#### Scenario: SaaS image after loss of the volume
- **GIVEN** an instance of the SaaS image whose `/cache/josh` volume is new and belongs to root
- **WHEN** alice clones her organization's repository
- **THEN** the clone succeeds without any other action, and the volume only contains josh caches (no token file)

### Requirement: Unprivileged process
All the processes of the OSS image MUST run under a non-administrator user, without any additional system capability, and the image MUST work with a read-only file system except for the temporary folder `/tmp`.

The SaaS image starts as root just long enough to prepare its volume (Railway volumes are mounted as root): `entrypoint.sh` MUST only create `/cache/josh` and the state folder, give them to the `git` user (UID 2001) if they do not already belong to it, then drop its privileges before launching anything else. Once started, no process of the SaaS image MUST NOT run as root; it MUST work with `--cap-drop=ALL` plus only the `CHOWN`, `SETUID` and `SETGID` capabilities, and no binary of the image SHALL keep a setuid or setgid bit.

#### Scenario: container user
- **WHEN** the OSS image is run with `docker run --read-only --tmpfs /tmp …` (read-only file system, with an in-memory `/tmp` folder as the only writable location) then the processes are listed
- **THEN** no process runs under the `root` user and the instance becomes ready

#### Scenario: SaaS image after dropping privileges
- **GIVEN** the SaaS image run with `--cap-drop=ALL --cap-add=CHOWN --cap-add=SETUID --cap-add=SETGID --security-opt=no-new-privileges:true`
- **WHEN** the instance is ready and the processes are listed
- **THEN** process no. 1 is `tini` and all processes, including `gitfacet-saas`, run as UID 2001
