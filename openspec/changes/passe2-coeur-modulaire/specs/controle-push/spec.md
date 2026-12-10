## MODIFIED Requirements

### Requirement: Upstream repository refusal
If the upstream repository or josh-proxy refuses the write, the gateway MUST refuse the push with the `amont` code, without automatic retry, and with a fixed explanation chosen according to the cause, in this order (`git` error output lowercased):

| Cause | Condition | Explanation |
|---|---|---|
| conflict | the head of `main` moved during the push, or the output contains `non-fast-forward`, `fetch first`, `stale info`, `cannot lock ref` | `main a changé pendant le push : faites git pull --rebase puis poussez à nouveau` ("main changed during the push: run git pull --rebase then push again") |
| rights | the output contains `write access to repository not granted`, `permission denied`, `permission to … denied`, `authentication failed`, `invalid username or password`, `bad credentials`, `resource not accessible by integration`, `returned error: 401` or `returned error: 403` (checked before the textual conflict) | `la passerelle n'a pas le droit d'écrire dans le dépôt amont : prévenez l'administrateur, réessayer n'y changera rien` ("the gateway is not allowed to write to the upstream repository: notify the administrator, retrying will not help") |
| rejection | the output contains `protected branch`, `gh006`, `gh013`, `repository rule violations`, `refusing to allow`, `hook declined` or `push declined` | `le dépôt amont a rejeté ce push par une de ses règles (branche protégée, contrôle obligatoire) : prévenez l'administrateur` ("the upstream repository rejected this push through one of its rules (protected branch, required check): notify the administrator") |
| unknown | otherwise | `le dépôt amont n'a pas enregistré l'écriture : réessayez, puis prévenez l'administrateur si l'échec persiste` ("the upstream repository did not record the write: retry, then notify the administrator if the failure persists") |

It MUST NOT relay the text of that refusal, which may contain the filter (hence hidden names), branch names or credentials. The log SHALL carry the cause (`cause=conflit|droits|rejet|inconnu`); for `droits`, at `error` level with a message starting with `ALERTE configuration amont`. The raw `git` output MUST only appear at `debug` level, with address credentials and `Authorization` headers masked. No partial commit MUST remain written.

#### Scenario: GitHub rule that refuses
- **GIVEN** a GitHub rule refuses writes on `main` during maintenance
- **WHEN** bob pushes an authorized change to `dev/choix-tech.md`
- **THEN** `git push` fails with the `amont` code and the explanation of the "rejection" cause, without the text returned by GitHub or by josh-proxy nor the service token
- **AND** the log contains the `amont` code, `cause=rejet` and not that text at `info` level

#### Scenario: read-only service token (R5)
- **GIVEN** the upstream answers `Write access to repository not granted`
- **WHEN** bob pushes an authorized change
- **THEN** `git push` fails with `git-acl: refusé : refs/heads/main : amont :` and the explanation of the "rights" cause, without `pull --rebase`
- **AND** the log contains an `ALERTE configuration amont` line
