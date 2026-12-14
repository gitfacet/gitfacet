# Tasks

## 1. Suite (done in this change)

- [x] 1.1 Instrumented relay, synthetic repository generator, measurement helpers (`tests/e2e/load/`)
- [x] 1.2 Scenarios A1-N1 and the strict expected-failure list; verify A1-I1 fail for their listed reason and J1-N1 pass on `main`
- [x] 1.3 Quick profile in the `ci` workflow, large profile in a manual workflow

## 2. Product decisions

- [ ] 2.1 Validate or amend each [NEW] requirement and its budget, then merge the requirements into the canonical specifications
- [ ] 2.2 Decide E1 (concurrent pushes on separate folders) and update the `controle-push` scenario "two simultaneous pushes"

## 3. Fixes (one pull request per defect; each removes its line from `known-failures.tsv`)

- [ ] 3.1 A1: one upstream operation at most per no-op command
- [ ] 3.2 B1: concurrent reads not serialized
- [ ] 3.3 C1: push cost bounded by the author's view
- [ ] 3.4 D1: push permit taken before any upstream read; `/ready` outside the josh queue
- [ ] 3.5 E1: per the decision 2.2
- [ ] 3.6 F1, F2: push outcome read back from the upstream, "outcome unknown" when impossible
- [ ] 3.7 G1: josh-proxy stopped after the gateway has drained
- [x] 3.8 H1: progress or keepalive during a push (change `fix-push-keepalive`: Git keepalive packet every 5 s by default)
- [ ] 3.9 I1: no read refused because rules loading waited behind other requests
