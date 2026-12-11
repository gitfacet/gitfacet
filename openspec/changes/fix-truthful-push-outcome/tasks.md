# Tasks

## 1. Code

- [x] 1.1 `push.rs`: read the upstream tip back after every write attempt, 10 s in all including the ancestry check (`read_back_loop`, `settles`); a failed read resets the observation to unknown
- [x] 1.2 `push.rs`: outcome decided by the upstream tip (`decide_outcome`); `Verdict::Unknown` with fixed line and `ng` reason
- [x] 1.3 `push.rs`: an error of the write call goes through the read-back instead of a 502
- [x] 1.4 `push.rs`: view of the written commit checked after acceptance, alert log and fixed warning on mismatch
- [x] 1.5 `push.rs`: a newer tip that descends from the written commit accepts the push (`Work::relate`: fetch of at most 100 commits, bounded in time; proofs only, otherwise unknown)
- [x] 1.5b Refusal only with a proof: failed write answered by the upstream with the tip on the base, or tip past the base along a fully known history without the commit
- [x] 1.6 Unit tests: final outcome table, settle rule, scripted read-back loop (late write, stale base then errors, budget kept with a hanging ancestry check, older tip), relation against `git http-backend` (descendant, moved, older than the base, beyond the depth, unreachable), fixed client lines
- [x] 1.7 Load suite: F1 requires an accepted push; F1 and F2 require the commit upstream (setup failure otherwise)

## 2. Tests

- [x] 2.1 Remove F1 from `tests/e2e/load/known-failures.tsv` (now accepted)
- [x] 2.2 Remove F2 as well: with this change alone the client gets "push outcome unknown" (josh stops with the gateway); with the shutdown order of lot 1 (#84) it should get "accepted"
- [x] 2.3 Quick load profile three times locally, security suite

## 3. Decisions (Antoine)

- [ ] 3.1 View of the written commit differs from the pushed commit: success with warning (implemented) or "unknown"
- [ ] 3.2 Write reported ok but tip unreadable: "unknown" (implemented, per `add-load-robustness-requirements`) or success
- [ ] 3.3 Merge the delta into `openspec/specs/controle-push/spec.md` once validated
