## 1. Modules (B1)

- [x] 1.1 `gitacl-tenant-saas`: `ClerkSaasResolver`, configuration, two caches, call deduplication, `upstream_denied`, `probe`, unit tests (fake `web`)
- [x] 1.2 `gitacl-josh-pool`: `JoshPool`, hardened launch, takeover, inactivity, disk, maintenance, unit tests (fake `josh-proxy`, fake disk)
- [x] 1.3 Port rotation over a range (josh-proxy listens without address reuse)

## 2. Binary and image (B2)

- [x] 2.1 `server/crates/saas`: wiring, refusal of absent `identity-dev` and of `OIDC_ORG_ID`
- [x] 2.2 `dist/Dockerfile.saas`: pinned base images, `su-exec`, `tini`, no setuid bit
- [x] 2.3 `dist/saas/entrypoint.sh`: volume preparation as root, then UID 2001

## 3. Test suites (B3)

- [x] 3.1 `tests/e2e/run-multitenant-e2e.sh` and `tests/e2e/multitenant/`: M01 to M12, no token in the log
- [x] 3.2 `tests/e2e/run-saas-live-smoke.sh`: M01 to M03 for real, `SKIP` without variables

## 4. Deltas and documentation (B4)

- [x] 4.1 `pool-josh`, `locataires-saas` specs and `image-deployable` delta
- [x] 4.2 `dist/saas/README.md`, `railway.toml`, `gitfacet-saas.example.env`

## 5. After merge (outside batch B)

- [ ] 5.1 CI `e2e-multitenant` job (batch A) green on Ubuntu
- [ ] 5.2 Real check on staging with the `gitfacet/e2e-tenant-a` and `-b` repositories
- [x] 5.3 Integration step of plan §3.7 (josh-pool in the OSS image)
