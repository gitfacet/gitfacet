## 1. Découpage (#22)

- [x] 1.1 `gitacl-core` : types, interfaces, `AclStore`, `gitcmd`, `secret`, `maintenance`
- [x] 1.2 Six modules dans `server/modules/`, binaire `git-acl-gateway` avec fonctionnalités Cargo
- [x] 1.3 `dist/assemble.sh` copie `server/modules` ; bancs en `UPSTREAM_BACKEND=local-git`

## 2. Entretien des paquets (#16)

- [x] 2.1 `PackMaintenance` (seuils 20 et 28, exclusion des pushs, délai 120 s)
- [x] 2.2 `StaticJosh` et `GITACL_JOSH_DIR` ; boucle shell retirée de `dist/entrypoint.sh`
- [x] 2.3 `tests/e2e/run-endurance.sh` et job `e2e-endurance`

## 3. Refus de l'amont (#23)

- [x] 3.1 `classify_upstream_failure` et explications fixes
- [x] 3.2 R5 vérifie l'absence de `pull --rebase`

## 4. Catalogue (#17)

- [x] 4.1 `tests/e2e/SCENARIOS.md` et commentaire de `core/lib.sh`
- [x] 4.2 Fixture déplacée dans `server/crates/acl/tests/fixtures/company-repo/`
