## 1. Modules (B1)

- [x] 1.1 `gitacl-tenant-saas` : `ClerkSaasResolver`, configuration, deux caches, déduplication des appels, `upstream_denied`, `probe`, tests unitaires (faux `web`)
- [x] 1.2 `gitacl-josh-pool` : `JoshPool`, lancement durci, reprise, inactivité, disque, entretien, tests unitaires (faux `josh-proxy`, faux disque)
- [x] 1.3 Rotation des ports sur une plage (josh-proxy écoute sans réutilisation d'adresse)

## 2. Binaire et image (B2)

- [x] 2.1 `server/crates/saas` : assemblage, refus de `identity-dev` absent et de `OIDC_ORG_ID`
- [x] 2.2 `dist/Dockerfile.saas` : images de base épinglées, `su-exec`, `tini`, aucun bit setuid
- [x] 2.3 `dist/saas/entrypoint.sh` : préparation du volume en root, puis UID 2001

## 3. Bancs (B3)

- [x] 3.1 `tests/e2e/run-multitenant-e2e.sh` et `tests/e2e/multitenant/` : M01 à M12, aucun jeton au journal
- [x] 3.2 `tests/e2e/run-saas-live-smoke.sh` : M01 à M03 en réel, `SKIP` sans variables

## 4. Écarts et documentation (B4)

- [x] 4.1 Specs `pool-josh`, `locataires-saas` et écart `image-deployable`
- [x] 4.2 `dist/saas/README.md`, `railway.toml`, `gitfacet-saas.example.env`

## 5. Après fusion (hors lot B)

- [ ] 5.1 Tâche `e2e-multitenant` de la CI (lot A) verte sur Ubuntu
- [ ] 5.2 Contrôle en réel sur la préproduction avec les dépôts `gitfacet/e2e-tenant-a` et `-b`
- [ ] 5.3 Étape d'intégration du plan §3.7 (josh-pool dans l'image OSS)
