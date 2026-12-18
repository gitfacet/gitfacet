# Tasks

## 1. V1 outbound prototype

- [x] 1.1 Resolve the machine through the tenant and ACL engines and sign inspect and push requests.
- [x] 1.2 Isolate the explicit facet graph and enforce single-pack limits before fast-forward push.
- [x] 1.3 Add encrypted bindings, provider operations, lease fencing, backoff and durable generation cleanup.
- [x] 1.4 Protect all admin operations with the caller's current root grant and test denials.
- [x] 1.5 Verify real Git isolation, ACL rotation planning, redaction, local PostgreSQL recovery, web tests and production build.

## 2. Live verification and rollout (deferred)

- [ ] 2.1 On a disposable private namespace, verify token lifecycle, expiry, pagination, Git authentication and 202 deletion behavior.
- [ ] 2.2 Probe force-push acceptance and orphan SHA-1 reads before and after revocation and deletion with synthetic data only. Keep rotation regardless of results.
- [ ] 2.3 Verify Kumo UI, Workers bindings, ArtifactFS and Claude Code resolve a replacement generation and lose access to the retired one.
- [ ] 2.4 Implement and measure staged multi-push checkpoints, quota accounting, merge boundaries and restart recovery.
- [ ] 2.5 Provision the encryption key and HTTPS gateway connection, monitor failed cleanup and rehearse key rotation.

## 3. V2 inbound sync (deferred)

- [ ] 3.1 Subscribe a Queue and Worker to push events and authenticate, deduplicate and suppress export echoes.
- [ ] 3.2 Quarantine incoming graphs and replay with current machine authorization and compare-and-swap.
- [ ] 3.3 Test conflicts, ACL drift, retired events, replay failures and dead-letter recovery.
