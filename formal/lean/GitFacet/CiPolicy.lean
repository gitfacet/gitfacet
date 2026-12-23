import GitFacet.PushPolicy

/-!
CI authority: `secrets.ci` declarations, main-governed workflows, dispatch, claim, runner
pools and log visibility (ADR-026).

Digests are the digested fields themselves, so SHA-256 collision resistance and the injectivity
of the byte encoding stay outside the model. Runner identity is an already authenticated
`(workspace, pool)` pair: OIDC verification, the executor and the secret store are trusted.
-/

namespace GitFacet

instance : LawfulBEq Role where
  eq_of_beq {a b} h := by cases a <;> cases b <;> first | rfl | cases h
  rfl {a} := by cases a <;> rfl

instance : LawfulBEq IdentityKind where
  eq_of_beq {a b} h := by cases a <;> cases b <;> first | rfl | cases h
  rfl {a} := by cases a <;> rfl

/-! ### Declarations -/

inductive CiTrigger where
  | pushMain | pushBranch | pullRequest
  deriving DecidableEq, Repr

structure CiJob where
  id : String
  on : List CiTrigger
  paths : List String := []
  agent : String
  secretsFrom : Option Path := none
  run : List String
  timeout : Nat := 15
  deriving DecidableEq, Repr

/-- One state of the repository. Secret names are kept beside the ACL: they never affect a
role. Lists are normalized (sorted, unique keys) by the parsers. -/
structure CiMain where
  acl : Acl
  secrets : List (Path × List String) := []
  workflows : List (Path × List CiJob) := []
  deriving Repr

def declaredSecrets (m : CiMain) (d : Path) : List String := (m.secrets.lookup d).getD []

def reservedSecretPrefixes : List (List Char) := ["GITHUB_".toList, "GITFACET_".toList]

def secretNameOk (n : String) : Bool :=
  let cs := n.toList
  cs.head?.any Char.isUpper && cs.length ≤ 64 &&
    cs.all (fun c => c.isUpper || c.isDigit || c == '_') &&
    !reservedSecretPrefixes.any (·.isPrefixOf cs)

def closedFolder (a : Acl) (d : Path) : Bool := (a.perms.lookup d).any fun r => !r.folder.inherit

def grantsAll (a : Acl) (d : Path) : Bool :=
  (a.perms.lookup d).any fun r => r.folder.grants.any fun g => g.1 == .group "all"

def humanAdmin (a : Acl) (d : Path) (e : DirectoryEntry) : Bool :=
  e.kind == .user && resolveDir a e.name d == .admin

/-- An empty declaration has no requirement. -/
def declarationOk (a : Acl) (d : Path) (names : List String) : Bool :=
  names.isEmpty || (!d.isEmpty && !isOrgPath d && names.length ≤ 100 && decide names.Nodup &&
    names.all secretNameOk && closedFolder a d && !grantsAll a d &&
    a.directory.any (humanAdmin a d))

def secretsValid (m : CiMain) : Bool := m.secrets.all fun s => declarationOk m.acl s.1 s.2

theorem ci_secret_requires_closed_human_admin (m : CiMain) (d : Path) (names : List String)
    (valid : secretsValid m = true) (declared : (d, names) ∈ m.secrets) (nonempty : names ≠ []) :
    d ≠ [] ∧
    (∃ rules, m.acl.perms.lookup d = some rules ∧ rules.folder.inherit = false ∧
      ∀ g ∈ rules.folder.grants, (g.1 == Principal.group "all") = false) ∧
    ∃ e ∈ m.acl.directory, e.kind = .user ∧ isService m.acl e.name = false ∧
      resolveDir m.acl e.name d = .admin := by
  have ok := List.all_eq_true.mp valid _ declared
  have ne : names.isEmpty = false := by simpa using nonempty
  simp only [declarationOk, ne, Bool.false_or, Bool.and_eq_true] at ok
  obtain ⟨⟨⟨⟨_, closed⟩, notAll⟩, admin⟩, root⟩ :
      (((True ∧ closedFolder m.acl d = true) ∧ (!grantsAll m.acl d) = true) ∧
        m.acl.directory.any (humanAdmin m.acl d) = true) ∧ (!d.isEmpty) = true :=
    ⟨⟨⟨⟨trivial, ok.1.1.2⟩, ok.1.2⟩, ok.2⟩, ok.1.1.1.1.1.1.1⟩
  refine ⟨by simpa using root, ?_, ?_⟩
  · cases found : m.acl.perms.lookup d with
    | none => simp [closedFolder, found] at closed
    | some rules =>
      refine ⟨rules, rfl, by simpa [closedFolder, found] using closed, ?_⟩
      intro g mem
      simp only [grantsAll, found, Option.any_some, Bool.not_eq_true'] at notAll
      have h := List.any_eq_false.mp notAll g mem
      simpa using h
  · obtain ⟨e, mem, he⟩ := List.any_eq_true.mp admin
    simp only [humanAdmin, Bool.and_eq_true, beq_iff_eq] at he
    refine ⟨e, mem, he.1, ?_, he.2⟩
    cases h : isService m.acl e.name with
    | false => rfl
    | true => exact absurd he.2 (service_never_admin_dir _ _ _ h)

theorem ci_reserved_secret_name_refused (m : CiMain) (d : Path) (names : List String)
    (n : String) (declared : (d, names) ∈ m.secrets) (mem : n ∈ names)
    (reserved : ∃ p ∈ reservedSecretPrefixes, p.isPrefixOf n.toList = true) :
    secretsValid m = false := by
  apply Bool.eq_false_iff.mpr
  intro valid
  have ok := List.all_eq_true.mp valid _ declared
  have ne : names.isEmpty = false := by cases names <;> simp_all
  simp only [declarationOk, ne, Bool.false_or, Bool.and_eq_true] at ok
  have good := List.all_eq_true.mp ok.1.1.1.2 n mem
  simp only [secretNameOk, Bool.and_eq_true, Bool.not_eq_true'] at good
  obtain ⟨p, hp, hn⟩ := reserved
  exact absurd hn (by simpa using List.any_eq_false.mp good.2 p hp)

/-! ### Workflow edits on main (P-14) -/

def jobById (jobs : List CiJob) (id : String) : Option CiJob := jobs.find? (·.id == id)

/-- Secret folders named by a job that was added, removed or altered, on either side. -/
def changedSecretDirs (old new : List CiJob) : List Path :=
  (old ++ new).filterMap fun j =>
    if jobById old j.id == jobById new j.id then none else j.secretsFrom

def secretFolderAdmin (m : CiMain) (u : String) (d : Path) : Bool :=
  closedFolder m.acl d && !(declaredSecrets m d).isEmpty && resolveDir m.acl u d == .admin

def workflowEditAuthorized (m : CiMain) (u : String) (dir : Path) (old new : List CiJob) : Bool :=
  resolveDir m.acl u dir == .admin && (changedSecretDirs old new).all (secretFolderAdmin m u)

inductive EditVerdict where
  | unauthorized | format | accepted
  deriving DecidableEq, Repr

/-- Authorization is decided before the shape of the new file is examined. -/
def checkWorkflowEdit (m : CiMain) (u : String) (dir : Path) (old new : List CiJob)
    (wellFormed : Bool) : EditVerdict :=
  if !workflowEditAuthorized m u dir old new then .unauthorized
  else if wellFormed then .accepted else .format

theorem ci_workflow_edit_requires_dual_human_admin (m : CiMain) (u : String) (dir : Path)
    (old new : List CiJob) (wellFormed : Bool)
    (passed : checkWorkflowEdit m u dir old new wellFormed ≠ .unauthorized) :
    isService m.acl u = false ∧ resolveDir m.acl u dir = .admin ∧
    ∀ d ∈ changedSecretDirs old new,
      closedFolder m.acl d = true ∧ resolveDir m.acl u d = .admin := by
  have auth : workflowEditAuthorized m u dir old new = true := by
    cases h : workflowEditAuthorized m u dir old new with
    | true => rfl
    | false => simp [checkWorkflowEdit, h] at passed
  simp only [workflowEditAuthorized, Bool.and_eq_true, beq_iff_eq, List.all_eq_true,
    secretFolderAdmin] at auth
  refine ⟨?_, auth.1, fun d mem => ⟨(auth.2 d mem).1.1, (auth.2 d mem).2⟩⟩
  cases h : isService m.acl u with
  | false => rfl
  | true => exact absurd auth.1 (service_never_admin_dir _ _ _ h)

/-- A new or altered job always contributes its secret folder, even when the edit leaves
`secrets_from` itself untouched. -/
theorem ci_changed_job_exposes_secret_dir (old new : List CiJob) (j : CiJob) (d : Path)
    (mem : j ∈ old ∨ j ∈ new) (changed : jobById old j.id ≠ jobById new j.id)
    (secret : j.secretsFrom = some d) : d ∈ changedSecretDirs old new := by
  apply List.mem_filterMap.mpr
  exact ⟨j, List.mem_append.mpr mem, by simp [changed, secret]⟩

theorem ci_changed_secret_dirs_symmetric (old new : List CiJob) (d : Path) :
    d ∈ changedSecretDirs old new ↔ d ∈ changedSecretDirs new old := by
  simp only [changedSecretDirs, List.mem_filterMap, List.mem_append]
  constructor <;> rintro ⟨j, mem, h⟩ <;> refine ⟨j, mem.symm, ?_⟩ <;>
    rw [Bool.beq_comm] <;> exact h

/-- P-14: an unauthorized caller gets one answer, whatever the file contains and whether or
not it parses. -/
theorem ci_unauthorized_edit_hides_format (m : CiMain) (u : String) (dir : Path)
    (old new : List CiJob) (w₁ w₂ : Bool)
    (denied : workflowEditAuthorized m u dir old new = false) :
    checkWorkflowEdit m u dir old new w₁ = .unauthorized ∧
    checkWorkflowEdit m u dir old new w₁ = checkWorkflowEdit m u dir old new w₂ := by
  simp [checkWorkflowEdit, denied]

/-! ### Dispatch -/

def readableFolders (a : Acl) (u : String) : List Path :=
  ([] :: a.perms.map (·.1)).eraseDups.filter fun d => (resolveDir a u d).canRead

/-- Everything a job may print: its own folder, the secret folder and all the agent reads. -/
def jobScope (m : CiMain) (dir : Path) (j : CiJob) : List Path :=
  (dir :: (j.secretsFrom.toList ++ readableFolders m.acl j.agent)).eraseDups

def readsAll (m : CiMain) (u : String) (scope : List Path) : Bool :=
  scope.all fun d => (resolveDir m.acl u d).canRead

/-- `provenance` maps each unmerged commit to an authenticated pusher. -/
structure DispatchRequest where
  workflowDir : Path
  job : CiJob
  trigger : CiTrigger
  identity : String
  commits : List String := []
  provenance : List (String × String) := []
  truncated : Bool := false
  approved : Bool := false
  usedMinutes : Nat := 0
  minuteLimit : Nat := 2000
  deriving Repr

def DispatchRequest.needsProvenance (r : DispatchRequest) : Bool :=
  !r.approved && r.trigger != .pushMain

def DispatchRequest.provenanceKnown (r : DispatchRequest) : Bool :=
  !r.commits.isEmpty && !r.truncated && r.commits.all fun c => r.provenance.any (·.1 == c)

/-- An explicit approval pins one revision and replaces its pushers with the approver. -/
def DispatchRequest.pushers (r : DispatchRequest) : List String :=
  if r.needsProvenance then (r.provenance.map (·.2)).eraseDups else []

inductive SkipReason where
  | unauthorized | missingProvenance | quota
  deriving DecidableEq, Repr

inductive DispatchOutcome where
  | queued | skipped (reason : SkipReason)
  deriving DecidableEq, Repr

def agentReadsSecret (m : CiMain) (j : CiJob) : Bool :=
  j.secretsFrom.all fun d => (resolveDir m.acl j.agent d).canRead

def dispatch (m : CiMain) (r : DispatchRequest) : DispatchOutcome :=
  let scope := jobScope m r.workflowDir r.job
  if !(agentReadsSecret m r.job && readsAll m r.identity scope) then .skipped .unauthorized
  else if r.needsProvenance && !r.provenanceKnown then .skipped .missingProvenance
  else if !r.pushers.all (readsAll m · scope) then .skipped .unauthorized
  else if r.usedMinutes + r.job.timeout > r.minuteLimit then .skipped .quota
  else .queued

theorem ci_scope_covers_agent_and_secret (m : CiMain) (dir : Path) (j : CiJob) (d : Path)
    (source : d = dir ∨ j.secretsFrom = some d ∨
      ((∃ rules, (d, rules) ∈ m.acl.perms) ∧ (resolveDir m.acl j.agent d).canRead = true)) :
    d ∈ jobScope m dir j := by
  simp only [jobScope, List.mem_eraseDups, List.mem_cons, List.mem_append, Option.mem_toList,
    readableFolders, List.mem_filter, List.mem_map]
  rcases source with h | h | ⟨⟨rules, mem⟩, reads⟩
  · exact Or.inl h
  · exact Or.inr (Or.inl h)
  · exact Or.inr (Or.inr ⟨Or.inr ⟨(d, rules), mem, rfl⟩, reads⟩)

theorem ci_unread_folder_fails_scope (m : CiMain) (u : String) (scope : List Path) (d : Path)
    (mem : d ∈ scope) (denied : (resolveDir m.acl u d).canRead = false) :
    readsAll m u scope = false :=
  List.all_eq_false.mpr ⟨d, mem, by simp [denied]⟩

/-- A trigger, or any pusher of an unmerged and unapproved branch, who cannot read one folder
readable by the agent, or the secret folder, prevents the job from starting. -/
theorem ci_no_exfiltration (m : CiMain) (r : DispatchRequest) (u : String) (d : Path)
    (actor : u = r.identity ∨
      (r.approved = false ∧ r.trigger ≠ .pushMain ∧ ∃ c, (c, u) ∈ r.provenance))
    (exposed : r.job.secretsFrom = some d ∨
      ((∃ rules, (d, rules) ∈ m.acl.perms) ∧ (resolveDir m.acl r.job.agent d).canRead = true))
    (denied : (resolveDir m.acl u d).canRead = false) :
    ∃ reason, dispatch m r = .skipped reason := by
  have fails := ci_unread_folder_fails_scope m u _ d
    (ci_scope_covers_agent_and_secret m r.workflowDir r.job d (Or.inr exposed)) denied
  rcases actor with rfl | ⟨manual, side, c, pushed⟩
  · exact ⟨.unauthorized, by simp [dispatch, fails]⟩
  · have pusher : u ∈ r.pushers := by
      have needs : r.needsProvenance = true := by simp [DispatchRequest.needsProvenance, manual, side]
      simp only [DispatchRequest.pushers, needs, ite_true, List.mem_eraseDups, List.mem_map]
      exact ⟨(c, u), pushed, rfl⟩
    have blocked : r.pushers.all (readsAll m · (jobScope m r.workflowDir r.job)) = false :=
      List.all_eq_false.mpr ⟨u, pusher, by simp [fails]⟩
    unfold dispatch
    simp only [blocked]
    split
    · exact ⟨_, rfl⟩
    · split
      · exact ⟨_, rfl⟩
      · exact ⟨.unauthorized, by simp⟩

theorem ci_unknown_provenance_never_queued (m : CiMain) (r : DispatchRequest)
    (manual : r.approved = false) (side : r.trigger ≠ .pushMain)
    (unknown : r.commits = [] ∨ r.truncated = true ∨
      ∃ c ∈ r.commits, ∀ p ∈ r.provenance, p.1 ≠ c) :
    dispatch m r ≠ .queued := by
  have needs : r.needsProvenance = true := by simp [DispatchRequest.needsProvenance, manual, side]
  have missing : r.provenanceKnown = false := by
    rcases unknown with h | h | ⟨c, mem, none⟩
    · simp [DispatchRequest.provenanceKnown, h]
    · simp [DispatchRequest.provenanceKnown, h]
    · have : r.commits.all (fun c => r.provenance.any (·.1 == c)) = false :=
        List.all_eq_false.mpr ⟨c, mem, by
          simp only [Bool.not_eq_true, List.any_eq_false]
          exact fun p h => by simpa using none p h⟩
      simp [DispatchRequest.provenanceKnown, this]
  unfold dispatch
  simp only [needs, missing]
  split <;> simp

/-- Branch content is data. Only `main` enters a decision. -/
structure CiRepo where
  main : CiMain
  branches : List (String × CiMain) := []

/-- The caller chooses a workflow and a job by name. Both come from `main`. -/
def dispatchNamed (repo : CiRepo) (dir : Path) (id : String)
    (request : CiJob → DispatchRequest) : Option DispatchOutcome :=
  ((repo.main.workflows.lookup dir).bind (jobById · id)).map fun j =>
    dispatch repo.main { request j with workflowDir := dir, job := j }

theorem ci_branch_content_has_no_authority (main : CiMain) (b₁ b₂ : List (String × CiMain))
    (dir : Path) (id : String) (request : CiJob → DispatchRequest) :
    dispatchNamed { main, branches := b₁ } dir id request =
      dispatchNamed { main, branches := b₂ } dir id request := rfl

/-! ### Claim -/

inductive RunnerKind where
  | fly | external
  deriving DecidableEq, Repr

/-- Authenticated runner identity. A pool belongs to exactly one workspace. -/
structure RunnerBinding where
  workspace : String
  pool : String
  deriving DecidableEq, Repr

/-- Fly receives secret bytes when the machine starts, so its digest also binds the names. -/
structure WorkflowDigest where
  job : CiJob
  names : Option (List String)
  deriving DecidableEq, Repr

def workflowDigest (m : CiMain) (kind : RunnerKind) (j : CiJob) : WorkflowDigest :=
  { job := j
    names := match kind with
      | .fly => j.secretsFrom.map (declaredSecrets m)
      | .external => none }

inductive RunStatus where
  | queued | running | completed | refused
  deriving DecidableEq, Repr

structure CiRun where
  jobId : String
  workflowDir : Path
  jobName : String
  digest : WorkflowDigest
  agent : String
  secretsFrom : Option Path
  identities : List String
  scope : List Path
  kind : RunnerKind
  runner : RunnerBinding
  deadline : Nat
  status : RunStatus := .queued
  deriving Repr

def queueRun (m : CiMain) (r : DispatchRequest) (jobId : String) (kind : RunnerKind)
    (runner : RunnerBinding) (deadline : Nat) : CiRun :=
  { jobId, kind, runner, deadline
    workflowDir := r.workflowDir
    jobName := r.job.id
    digest := workflowDigest m kind r.job
    agent := r.job.agent
    secretsFrom := r.job.secretsFrom
    identities := r.identity :: r.pushers
    scope := jobScope m r.workflowDir r.job }

def currentJob (m : CiMain) (run : CiRun) : Option CiJob :=
  (m.workflows.lookup run.workflowDir).bind (jobById · run.jobName)

structure ClaimGrant where
  job : CiJob
  allowlist : List String
  deriving DecidableEq, Repr

def claimable (m : CiMain) (run : CiRun) (runner : RunnerBinding) (now : Nat) (j : CiJob) : Prop :=
  run.status = .queued ∧ now ≤ run.deadline ∧ runner = run.runner ∧
  j.agent = run.agent ∧ j.secretsFrom = run.secretsFrom ∧
  workflowDigest m run.kind j = run.digest ∧ agentReadsSecret m j = true ∧
  (jobScope m run.workflowDir j).all (run.scope.contains ·) = true ∧
  run.identities.all (readsAll m · (jobScope m run.workflowDir j)) = true

instance (m : CiMain) (run : CiRun) (runner : RunnerBinding) (now : Nat) (j : CiJob) :
    Decidable (claimable m run runner now j) := by unfold claimable; infer_instance

/-- `m` is `main` as read by this claim. The grant carries names only, never values. -/
def claim (m : CiMain) (run : CiRun) (runner : RunnerBinding) (now : Nat) : Option ClaimGrant :=
  (currentJob m run).bind fun j =>
    if claimable m run runner now j then
      some { job := j, allowlist := (j.secretsFrom.map (declaredSecrets m)).getD [] }
    else none

def consumeRun (run : CiRun) : CiRun := { run with status := .running }

theorem ci_claim_accepted (m : CiMain) (run : CiRun) (runner : RunnerBinding) (now : Nat)
    (g : ClaimGrant) (ok : claim m run runner now = some g) :
    currentJob m run = some g.job ∧ claimable m run runner now g.job ∧
    g.allowlist = (g.job.secretsFrom.map (declaredSecrets m)).getD [] := by
  obtain ⟨j, found, h⟩ := Option.bind_eq_some_iff.mp ok
  split at h
  · rename_i good
    cases h
    exact ⟨found, good, rfl⟩
  · contradiction

theorem ci_revoked_secret_never_injected (m : CiMain) (run : CiRun) (runner : RunnerBinding)
    (now : Nat) (g : ClaimGrant) (secret : String)
    (removed : ∀ d, run.secretsFrom = some d → secret ∉ declaredSecrets m d)
    (ok : claim m run runner now = some g) : secret ∉ g.allowlist := by
  obtain ⟨_, good, allow⟩ := ci_claim_accepted m run runner now g ok
  rw [allow, good.2.2.2.2.1]
  cases h : run.secretsFrom with
  | none => simp
  | some d => simpa using removed d h

/-- On Fly the names were injected at launch, so any change to them stops the claim. -/
theorem ci_fly_declaration_drift_refused (m₀ m : CiMain) (r : DispatchRequest) (jobId : String)
    (runner claimant : RunnerBinding) (deadline now : Nat) (d : Path)
    (secret : r.job.secretsFrom = some d) (drift : declaredSecrets m d ≠ declaredSecrets m₀ d) :
    claim m (queueRun m₀ r jobId .fly runner deadline) claimant now = none := by
  cases h : claim m (queueRun m₀ r jobId .fly runner deadline) claimant now with
  | none => rfl
  | some g =>
    obtain ⟨_, good, _⟩ := ci_claim_accepted _ _ _ _ _ h
    have digest := good.2.2.2.2.2.1
    simp only [queueRun, workflowDigest, WorkflowDigest.mk.injEq] at digest
    simp [digest.1, secret, drift] at digest

theorem ci_claim_drift_fail_closed (m : CiMain) (run : CiRun) (runner : RunnerBinding) (now : Nat)
    (drift : runner ≠ run.runner ∨ currentJob m run = none ∨
      ∃ j, currentJob m run = some j ∧ (j.agent ≠ run.agent ∨ j.secretsFrom ≠ run.secretsFrom ∨
        workflowDigest m run.kind j ≠ run.digest)) :
    claim m run runner now = none := by
  cases h : claim m run runner now with
  | none => rfl
  | some g =>
    obtain ⟨found, good, _⟩ := ci_claim_accepted m run runner now g h
    rcases drift with bad | bad | ⟨j, current, bad⟩
    · exact absurd good.2.2.1 bad
    · simp [found] at bad
    · rw [found] at current
      cases current
      rcases bad with bad | bad | bad
      · exact absurd good.2.2.2.1 bad
      · exact absurd good.2.2.2.2.1 bad
      · exact absurd good.2.2.2.2.2.1 bad

/-- End to end: what runs is exactly the job that was authorized. -/
theorem ci_claim_runs_dispatched_job (m₀ m : CiMain) (r : DispatchRequest) (jobId : String)
    (kind : RunnerKind) (runner claimant : RunnerBinding) (deadline now : Nat) (g : ClaimGrant)
    (ok : claim m (queueRun m₀ r jobId kind runner deadline) claimant now = some g) :
    g.job = r.job := by
  obtain ⟨_, good, _⟩ := ci_claim_accepted _ _ _ _ _ ok
  have digest := good.2.2.2.2.2.1
  simp only [queueRun, workflowDigest, WorkflowDigest.mk.injEq] at digest
  exact digest.1

theorem ci_pool_cross_tenant_refused (m : CiMain) (run : CiRun) (runner : RunnerBinding)
    (now : Nat) (foreign : runner.workspace ≠ run.runner.workspace ∨ runner.pool ≠ run.runner.pool) :
    claim m run runner now = none := by
  apply ci_claim_drift_fail_closed
  left
  intro same
  rcases foreign with h | h <;> exact h (by rw [same])

/-- Rights are resolved again on the `main` read by the claim, for the trigger and all pushers. -/
theorem ci_claim_rechecks_revoked_readers (m : CiMain) (run : CiRun) (runner : RunnerBinding)
    (now : Nat) (u : String) (d : Path) (actor : u ∈ run.identities)
    (exposed : run.secretsFrom = some d ∨
      ((∃ rules, (d, rules) ∈ m.acl.perms) ∧ (resolveDir m.acl run.agent d).canRead = true))
    (denied : (resolveDir m.acl u d).canRead = false) : claim m run runner now = none := by
  cases h : claim m run runner now with
  | none => rfl
  | some g =>
    obtain ⟨_, good, _⟩ := ci_claim_accepted m run runner now g h
    have inScope : d ∈ jobScope m run.workflowDir g.job := by
      apply ci_scope_covers_agent_and_secret
      rw [good.2.2.2.1, good.2.2.2.2.1]
      exact Or.inr exposed
    have reads := List.all_eq_true.mp good.2.2.2.2.2.2.2.2 u actor
    simp [ci_unread_folder_fails_scope m u _ d inScope denied] at reads

theorem ci_claim_single_use (m : CiMain) (run : CiRun) (runner : RunnerBinding) (now : Nat) :
    claim m (consumeRun run) runner now = none := by
  cases h : claim m (consumeRun run) runner now with
  | none => rfl
  | some g => exact absurd (ci_claim_accepted _ _ _ _ _ h).2.1.1 (by simp [consumeRun])

theorem ci_expired_claim_refused (m : CiMain) (run : CiRun) (runner : RunnerBinding) (now : Nat)
    (late : run.deadline < now) : claim m run runner now = none := by
  cases h : claim m run runner now with
  | none => rfl
  | some g =>
    have := (ci_claim_accepted _ _ _ _ _ h).2.1.2.1
    omega

/-! ### Runs and logs -/

def canViewRun (m : CiMain) (u : String) (run : CiRun) : Bool :=
  readsAll m u (run.workflowDir :: run.scope)

/-- `none` is the not-found answer. Status is not consulted: live logs use the same gate. -/
def viewRun (m : CiMain) (u : String) (run : Option (CiRun × String)) : Option (CiRun × String) :=
  run.filter fun r => canViewRun m u r.1

/-- A denied caller cannot tell two logs apart, nor a hidden run from a missing one. -/
theorem ci_log_noninterference (m : CiMain) (u : String) (run : CiRun) (d : Path)
    (inScope : d = run.workflowDir ∨ d ∈ run.scope)
    (denied : (resolveDir m.acl u d).canRead = false) :
    canViewRun m u run = false ∧
    ∀ log₁ log₂, viewRun m u (some (run, log₁)) = viewRun m u (some (run, log₂)) ∧
      viewRun m u (some (run, log₁)) = viewRun m u none := by
  have hidden : canViewRun m u run = false :=
    ci_unread_folder_fails_scope m u _ d (by simpa using inScope) denied
  exact ⟨hidden, by simp [viewRun, Option.filter, hidden]⟩

end GitFacet
