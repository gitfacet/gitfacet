import GitFacet.PushPolicy

/-!
Merge protection. `evaluateV1` is the policy the web service enforces today: four fields, over
the net diff. `evaluateMerge` generalizes it with an approval count, resolved inline threads and
the commits in the range. Every gate applies to a merge that touches a protected path; `**`
protects them all.

Unicode normalization and non-ASCII case folding happen before the model.
-/

namespace GitFacet

/-! ### Protected paths -/

/-- `*` matches any run of characters inside one segment. -/
def segmentMatch : List Char → List Char → Bool
  | [], [] => true
  | [], _ :: _ => false
  | p :: ps, [] => p == '*' && segmentMatch ps []
  | p :: ps, c :: cs =>
    if p == '*' then segmentMatch ps (c :: cs) || segmentMatch (p :: ps) cs
    else p == c && segmentMatch ps cs
termination_by p c => p.length + c.length

/-- `**` matches any number of segments, including none. -/
def globMatch : Path → Path → Bool
  | [], [] => true
  | [], _ :: _ => false
  | p :: ps, [] => p == "**" && globMatch ps []
  | p :: ps, s :: ss =>
    if p == "**" then globMatch ps (s :: ss) || globMatch (p :: ps) ss
    else segmentMatch p.toList s.toList && globMatch ps ss
termination_by p s => p.length + s.length

def foldPath (p : Path) : Path :=
  (p.filter fun s => s != "" && s != ".").map fun s => String.ofList (s.toList.map Char.toLower)

/-- A path that cannot be classified is protected. -/
def protectedPath (patterns : List Path) (p : Path) : Bool :=
  let q := foldPath p
  q.isEmpty || q.contains ".." || patterns.any fun g => globMatch (foldPath g) q

/-! ### Pull request -/

/-- A creation has no old path and a deletion no new one. A rename has both. -/
structure FileEdit where
  old : Option Path
  new : Option Path
  deriving Repr

def FileEdit.paths (e : FileEdit) : List Path := e.old.toList ++ e.new.toList

inductive Opinion where
  | approve | requestChanges | comment
  deriving DecidableEq, Repr

structure PullReview where
  author : String
  revision : String
  opinion : Opinion
  deriving Repr

/-- The exact comparison under review: both tips, their base and the images it reads. -/
structure CiEvidence where
  base : String
  head : String
  target : String
  images : List (String × List String)
  deriving DecidableEq, Repr

inductive CheckConclusion where
  | success | skipped | failure | cancelled
  deriving DecidableEq, Repr

/-- No conclusion means that the check has not completed. -/
structure CheckRun where
  conclusion : Option CheckConclusion
  inputs : CiEvidence
  deriving Repr

structure PullThread where
  inline : Bool
  resolved : Bool
  deriving Repr

structure PullState where
  opener : String
  revision : String
  evidence : CiEvidence
  diff : List FileEdit
  history : List (List FileEdit) := []
  reviews : List PullReview := []
  checks : List CheckRun := []
  threads : List PullThread := []
  deriving Repr

structure MergePolicy where
  enabled : Bool
  protectedPaths : List Path
  requireThirdPartyApproval : Bool := true
  requireGreenCi : Bool := true
  requiredApprovals : Nat := 0
  requireResolvedThreads : Bool := false
  deriving Repr

def touchedPaths (s : PullState) : List Path := (s.diff ++ s.history.flatten).flatMap FileEdit.paths

def touchesProtected (pol : MergePolicy) (s : PullState) : Bool :=
  (touchedPaths s).any (protectedPath pol.protectedPaths)

/-! ### Gates -/

def decisiveReviews (s : PullState) : List PullReview :=
  s.reviews.filter fun r => r.revision == s.revision && r.opinion != .comment

def latestReview (s : PullState) (author : String) : Option PullReview :=
  (decisiveReviews s).reverse.find? (·.author == author)

def reviewers (s : PullState) : List String := ((decisiveReviews s).map (·.author)).eraseDups

/-- Distinct people, other than the opener, whose last word on this revision is an approval. -/
def approvers (s : PullState) : List String :=
  (reviewers s).filter fun a => a != s.opener && (latestReview s a).any (·.opinion == .approve)

def changesRequested (s : PullState) : Bool :=
  (reviewers s).any fun a => (latestReview s a).any (·.opinion == .requestChanges)

def approvalsNeeded (pol : MergePolicy) : Nat :=
  max pol.requiredApprovals (if pol.requireThirdPartyApproval then 1 else 0)

def approvalGate (pol : MergePolicy) (s : PullState) : Bool :=
  approvalsNeeded pol == 0 ||
    (!changesRequested s && decide (approvalsNeeded pol ≤ (approvers s).length))

def evidenceUsable (e : CiEvidence) : Bool :=
  !e.images.isEmpty && e.images.all fun i => !i.2.isEmpty

/-- A run may read more than the pull request does, never less, and at the same tips. -/
def attests (run current : CiEvidence) : Bool :=
  evidenceUsable run && run.base == current.base && run.head == current.head &&
    run.target == current.target &&
    current.images.all fun i => i.2.all ((run.images.lookup i.1).getD []).contains

def ciGate (s : PullState) : Bool :=
  evidenceUsable s.evidence &&
    s.checks.all (fun c => (c.conclusion == some .success || c.conclusion == some .skipped) &&
      attests c.inputs s.evidence) &&
    s.checks.any (·.conclusion == some .success)

def threadGate (s : PullState) : Bool := s.threads.all fun t => !t.inline || t.resolved

inductive MergeVerdict where
  | allowed | invalidPolicy | approvalRequired | ciRequired | threadsUnresolved
  deriving DecidableEq, Repr

def evaluateMerge (pol : MergePolicy) (s : PullState) : MergeVerdict :=
  if pol.enabled && pol.protectedPaths.isEmpty then .invalidPolicy
  else if !(pol.enabled && touchesProtected pol s) then .allowed
  else if !approvalGate pol s then .approvalRequired
  else if pol.requireGreenCi && !ciGate s then .ciRequired
  else if pol.requireResolvedThreads && !threadGate s then .threadsUnresolved
  else .allowed

def evaluateV1 (pol : MergePolicy) (s : PullState) : MergeVerdict :=
  evaluateMerge { pol with requiredApprovals := 0, requireResolvedThreads := false }
    { s with history := [] }

/-! ### Theorems -/

theorem protected_merge_passes_every_gate (pol : MergePolicy) (s : PullState)
    (enabled : pol.enabled = true) (touched : touchesProtected pol s = true)
    (merged : evaluateMerge pol s = .allowed) :
    approvalGate pol s = true ∧ (pol.requireGreenCi = true → ciGate s = true) ∧
    (pol.requireResolvedThreads = true → threadGate s = true) := by
  unfold evaluateMerge at merged
  split at merged
  · contradiction
  · simp only [enabled, touched, Bool.and_self, Bool.not_true, Bool.false_eq_true, ite_false] at merged
    split at merged
    · contradiction
    · split at merged
      · contradiction
      · split at merged
        · contradiction
        · simp_all

theorem approver_is_third_party (s : PullState) (a : String) (mem : a ∈ approvers s) :
    a ≠ s.opener ∧ ∃ r ∈ s.reviews, r.author = a ∧ r.revision = s.revision ∧
      r.opinion = .approve := by
  simp only [approvers, List.mem_filter, Bool.and_eq_true, bne_iff_ne] at mem
  obtain ⟨_, third, latest⟩ := mem
  refine ⟨third, ?_⟩
  cases found : latestReview s a with
  | none => simp [found] at latest
  | some r =>
    have author := List.find?_some found
    have inside := List.mem_reverse.mp (List.mem_of_find?_eq_some found)
    simp only [decisiveReviews, List.mem_filter, Bool.and_eq_true, beq_iff_eq] at inside
    exact ⟨r, inside.1, by simpa using author, inside.2.1, by simpa [found] using latest⟩

private theorem nodup_eraseDups (l : List String) : l.eraseDups.Nodup := by
  match l with
  | [] => simp
  | a :: rest =>
    rw [List.eraseDups_cons, List.nodup_cons]
    refine ⟨by simp [List.mem_eraseDups], ?_⟩
    have : (rest.filter fun b => !b == a).length < (a :: rest).length :=
      Nat.lt_succ_of_le (List.length_filter_le _ _)
    exact nodup_eraseDups _
termination_by l.length

/-- A protected merge has enough distinct approvers of the current revision. None of them is
the opener, so approving one's own change never counts, in either gate. -/
theorem protected_merge_requires_distinct_approval (pol : MergePolicy) (s : PullState)
    (enabled : pol.enabled = true) (touched : touchesProtected pol s = true)
    (required : pol.requireThirdPartyApproval = true ∨ 0 < pol.requiredApprovals)
    (merged : evaluateMerge pol s = .allowed) :
    ∃ people : List String, people.Nodup ∧ 1 ≤ people.length ∧
      pol.requiredApprovals ≤ people.length ∧
      ∀ a ∈ people, a ≠ s.opener ∧ ∃ r ∈ s.reviews, r.author = a ∧
        r.revision = s.revision ∧ r.opinion = .approve := by
  have gate := (protected_merge_passes_every_gate pol s enabled touched merged).1
  have needed : 1 ≤ approvalsNeeded pol ∧ pol.requiredApprovals ≤ approvalsNeeded pol := by
    unfold approvalsNeeded
    rcases required with h | h
    · simp only [h, ite_true]; omega
    · omega
  have enough : approvalsNeeded pol ≤ (approvers s).length := by
    simp only [approvalGate, Bool.or_eq_true, beq_iff_eq, Bool.and_eq_true, decide_eq_true_eq] at gate
    rcases gate with h | h
    · omega
    · exact h.2
  exact ⟨approvers s, (nodup_eraseDups _).sublist List.filter_sublist, by omega, by omega,
    approver_is_third_party s⟩

theorem self_approval_never_merges (pol : MergePolicy) (s : PullState)
    (enabled : pol.enabled = true) (touched : touchesProtected pol s = true)
    (required : pol.requireThirdPartyApproval = true ∨ 0 < pol.requiredApprovals)
    (onlySelf : ∀ r ∈ s.reviews, r.opinion = .approve → r.author = s.opener) :
    evaluateMerge pol s ≠ .allowed := by
  intro merged
  obtain ⟨people, _, some, _, third⟩ :=
    protected_merge_requires_distinct_approval pol s enabled touched required merged
  cases people with
  | nil => simp at some
  | cons a rest =>
    obtain ⟨other, r, mem, author, _, approve⟩ := third a (by simp)
    exact other (author ▸ onlySelf r mem approve)

/-- Some check succeeded on the exact base, head and target under review, and no check that
ran on another revision is tolerated beside it. -/
theorem protected_merge_requires_exact_revision_ci (pol : MergePolicy) (s : PullState)
    (enabled : pol.enabled = true) (touched : touchesProtected pol s = true)
    (required : pol.requireGreenCi = true) (merged : evaluateMerge pol s = .allowed) :
    (∃ c ∈ s.checks, c.conclusion = some .success) ∧
    ∀ c ∈ s.checks, c.inputs.base = s.evidence.base ∧ c.inputs.head = s.evidence.head ∧
      c.inputs.target = s.evidence.target := by
  have gate := (protected_merge_passes_every_gate pol s enabled touched merged).2.1 required
  simp only [ciGate, Bool.and_eq_true, List.all_eq_true, List.any_eq_true, beq_iff_eq] at gate
  refine ⟨gate.2, fun c mem => ?_⟩
  have exact := (gate.1.2 c mem).2
  simp only [attests, Bool.and_eq_true, beq_iff_eq] at exact
  exact ⟨exact.1.1.1.2, exact.1.1.2, exact.1.2⟩

theorem stale_green_ci_never_merges (pol : MergePolicy) (s : PullState)
    (enabled : pol.enabled = true) (touched : touchesProtected pol s = true)
    (required : pol.requireGreenCi = true)
    (stale : ∀ c ∈ s.checks, c.conclusion = some .success → c.inputs.head ≠ s.evidence.head) :
    evaluateMerge pol s ≠ .allowed := by
  intro merged
  obtain ⟨⟨c, mem, green⟩, exact⟩ :=
    protected_merge_requires_exact_revision_ci pol s enabled touched required merged
  exact stale c mem green (exact c mem).2.1

/-- Either side of a rename, in the diff or in any commit of the range, turns protection on. -/
theorem protected_path_in_history_or_rename_triggers_gate (pol : MergePolicy) (s : PullState)
    (e : FileEdit) (p : Path) (recorded : e ∈ s.diff ∨ ∃ commit ∈ s.history, e ∈ commit)
    (side : e.old = some p ∨ e.new = some p)
    (guarded : protectedPath pol.protectedPaths p = true) :
    touchesProtected pol s = true ∧
    (pol.enabled = true → evaluateMerge pol s = .allowed → approvalGate pol s = true ∧
      (pol.requireGreenCi = true → ciGate s = true) ∧
      (pol.requireResolvedThreads = true → threadGate s = true)) := by
  have touched : touchesProtected pol s = true := by
    refine List.any_eq_true.mpr ⟨p, ?_, guarded⟩
    simp only [touchedPaths, List.mem_flatMap, List.mem_append, List.mem_flatten, FileEdit.paths,
      Option.mem_toList]
    exact ⟨e, recorded, side⟩
  exact ⟨touched, fun enabled => protected_merge_passes_every_gate pol s enabled touched⟩

theorem protected_merge_requires_resolved_threads (pol : MergePolicy) (s : PullState)
    (enabled : pol.enabled = true) (touched : touchesProtected pol s = true)
    (required : pol.requireResolvedThreads = true) (t : PullThread) (mem : t ∈ s.threads)
    (inline : t.inline = true) (unresolved : t.resolved = false) :
    evaluateMerge pol s ≠ .allowed := by
  intro merged
  have gate := (protected_merge_passes_every_gate pol s enabled touched merged).2.2 required
  have := List.all_eq_true.mp gate t mem
  simp [inline, unresolved] at this

/-- The generalized policy only tightens: it never allows a merge that v1 refuses. -/
theorem generalized_protection_refines_v1 (pol : MergePolicy) (s : PullState)
    (merged : evaluateMerge pol s = .allowed) : evaluateV1 pol s = .allowed := by
  let pol₁ : MergePolicy := { pol with requiredApprovals := 0, requireResolvedThreads := false }
  let s₁ : PullState := { s with history := [] }
  show evaluateMerge pol₁ s₁ = .allowed
  have valid : (pol.enabled && pol.protectedPaths.isEmpty) = false := by
    apply Bool.eq_false_iff.mpr
    intro h
    simp [evaluateMerge, h] at merged
  by_cases active : pol.enabled = true ∧ touchesProtected pol₁ s₁ = true
  · obtain ⟨enabled, touched₁⟩ := active
    have touched : touchesProtected pol s = true := by
      obtain ⟨p, mem, guarded⟩ := List.any_eq_true.mp touched₁
      refine List.any_eq_true.mpr ⟨p, ?_, guarded⟩
      simp only [touchedPaths, List.mem_flatMap, List.mem_append] at mem ⊢
      obtain ⟨e, inside, side⟩ := mem
      exact ⟨e, Or.inl (by simpa [s₁] using inside), side⟩
    obtain ⟨approval, ci, _⟩ := protected_merge_passes_every_gate pol s enabled touched merged
    have approval₁ : approvalGate pol₁ s₁ = true := by
      simp only [approvalGate, Bool.or_eq_true, beq_iff_eq, Bool.and_eq_true,
        decide_eq_true_eq] at approval ⊢
      have less : approvalsNeeded pol₁ ≤ approvalsNeeded pol := by
        simp only [approvalsNeeded, pol₁]; omega
      rcases approval with h | ⟨calm, enough⟩
      · left; omega
      · exact Or.inr ⟨calm, Nat.le_trans less enough⟩
    have ci₁ : (pol₁.requireGreenCi && !ciGate s₁) = false := by
      cases h : pol.requireGreenCi with
      | false => rfl
      | true =>
        have : ciGate s₁ = true := ci h
        simp [this]
    have valid₁ : (pol₁.enabled && pol₁.protectedPaths.isEmpty) = false := valid
    simp [evaluateMerge, valid₁, approval₁, ci₁, pol₁]
  · have valid₁ : (pol₁.enabled && pol₁.protectedPaths.isEmpty) = false := valid
    have idle : (pol₁.enabled && touchesProtected pol₁ s₁) = false := by
      apply Bool.eq_false_iff.mpr
      intro h
      exact active (by simpa [pol₁] using h)
    simp [evaluateMerge, valid₁, idle]

end GitFacet
