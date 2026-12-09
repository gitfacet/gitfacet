## MODIFIED Requirements

### Requirement: Refus du dépôt amont
Si le dépôt amont ou josh-proxy refuse l'écriture, la passerelle MUST refuser le push avec le code `amont`, sans relance automatique, et une explication fixe choisie selon la cause, dans cet ordre (sortie d'erreur de `git` passée en minuscules) :

| Cause | Condition | Explication |
|---|---|---|
| conflit | la tête de `main` a bougé pendant le push, ou la sortie contient `non-fast-forward`, `fetch first`, `stale info`, `cannot lock ref` | `main a changé pendant le push : faites git pull --rebase puis poussez à nouveau` |
| droits | la sortie contient `write access to repository not granted`, `permission denied`, `permission to … denied`, `authentication failed`, `invalid username or password`, `bad credentials`, `resource not accessible by integration`, `returned error: 401` ou `returned error: 403` (vérifié avant le conflit textuel) | `la passerelle n'a pas le droit d'écrire dans le dépôt amont : prévenez l'administrateur, réessayer n'y changera rien` |
| rejet | la sortie contient `protected branch`, `gh006`, `gh013`, `repository rule violations`, `refusing to allow`, `hook declined` ou `push declined` | `le dépôt amont a rejeté ce push par une de ses règles (branche protégée, contrôle obligatoire) : prévenez l'administrateur` |
| inconnu | sinon | `le dépôt amont n'a pas enregistré l'écriture : réessayez, puis prévenez l'administrateur si l'échec persiste` |

Elle MUST NOT relayer le texte de ce refus, qui peut contenir le filtre (donc des noms cachés), des noms de branches ou des identifiants. Le journal SHALL porter la cause (`cause=conflit|droits|rejet|inconnu`) ; pour `droits`, au niveau `error` avec un message qui commence par `ALERTE configuration amont`. La sortie brute de `git` MUST n'apparaître qu'au niveau `debug`, identifiants des adresses et en-têtes `Authorization` masqués. Aucun commit partiel MUST rester écrit.

#### Scenario: règle GitHub qui refuse
- **GIVEN** une règle GitHub refuse les écritures sur `main` pendant une maintenance
- **WHEN** bob pousse un changement autorisé de `dev/choix-tech.md`
- **THEN** `git push` échoue avec le code `amont` et l'explication de la cause « rejet », sans le texte renvoyé par GitHub ou par josh-proxy ni le jeton de service
- **AND** le journal contient le code `amont`, `cause=rejet` et pas ce texte au niveau `info`

#### Scenario: jeton de service en lecture seule (R5)
- **GIVEN** l'amont répond `Write access to repository not granted`
- **WHEN** bob pousse un changement autorisé
- **THEN** `git push` échoue avec `git-acl: refusé : refs/heads/main : amont :` et l'explication de la cause « droits », sans `pull --rebase`
- **AND** le journal contient une ligne `ALERTE configuration amont`
