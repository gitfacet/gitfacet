# Tasks

## 1. Code

- [x] 1.1 `push.rs`: read the upstream tip back after every write attempt, retries bounded to 10 s (`read_back`, `conclusive`)
- [x] 1.2 `push.rs`: outcome decided by the upstream tip (`decide_outcome`); `Verdict::Unknown` with fixed line and `ng` reason
- [x] 1.3 `push.rs`: an error of the write call goes through the read-back instead of a 502
- [x] 1.4 `push.rs`: view at the new tip checked after acceptance, alert log and fixed warning on mismatch
- [x] 1.5 `push.rs`: a newer tip that descends from the replayed commit accepts the push (`Work::descends_from`: fetch of the missing commits only, bounded in time; not checkable → unknown)
- [x] 1.6 Unit tests: outcome table (write ok / failed × commit at the tip / below it / absent × tip readable / unreadable), conclusive reads, ancestry check against a local HTTP server, fixed client lines

## 2. Tests

- [x] 2.1 Remove F1 from `tests/e2e/load/known-failures.tsv` (now accepted)
- [x] 2.2 Remove F2 as well: with this change alone the client gets "push outcome unknown" (josh stops with the gateway); with the shutdown order of lot 1 (#84) it should get "accepted"
- [x] 2.3 Quick load profile three times locally, security suite

## 3. Decisions (Antoine)

- [ ] 3.1 View at the new tip differs from the pushed commit: success with warning (implemented) or "unknown"
- [ ] 3.2 Write reported ok but tip unreadable: "unknown" (implemented, per `add-load-robustness-requirements`) or success
- [ ] 3.3 Merge the delta into `openspec/specs/controle-push/spec.md` once validated
