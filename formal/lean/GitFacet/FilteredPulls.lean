import GitFacet.Projection
import GitFacet.PushPolicy

namespace GitFacet

/-- Each side is anchored independently at its merge base with main. -/
structure RevisionImage where
  path : Path
  state : Nat
  rank : Nat

structure RevisionEdge where
  oldImages : List RevisionImage
  newImages : List RevisionImage

def RevisionEdge.images (e : RevisionEdge) := e.oldImages ++ e.newImages

abbrev Revision := List RevisionEdge

structure ReviewedTips where
  source : String
  target : String
  main : String
  deriving DecidableEq

inductive PullMode where
  | live (latest : Revision)
  | frozen

structure FilteredPull where
  history : List Revision
  mode : PullMode
  reviewed : ReviewedTips

def revisions (pr : FilteredPull) : List Revision :=
  match pr.mode with
  | .live latest => latest :: pr.history
  | .frozen => pr.history

/-- Current group membership is always resolved against today's default
branch. Reachability is checked again even for stored revision evidence. -/
structure ReviewPolicy where
  current : Acl
  states : History
  moves : List Move
  reachable : Nat → Nat → Bool

def historyAllows (policy : ReviewPolicy) (u : String) (i : RevisionImage) : Bool :=
  policy.reachable i.state i.rank &&
  visibleAt policy.states u i.path (retainedMoves policy.states u policy.moves) i.state i.rank

def imageReadable (policy : ReviewPolicy) (u : String) (i : RevisionImage) : Bool :=
  readable policy.current u i.path && historyAllows policy u i

def hasEvidence (pr : FilteredPull) : Bool :=
  !(revisions pr).isEmpty && (revisions pr).all fun rev => !(rev.flatMap RevisionEdge.images).isEmpty

def requestVisible (policy : ReviewPolicy) (u : String) (pr : FilteredPull) : Bool :=
  hasEvidence pr && (revisions pr).all fun rev =>
    rev.all fun edge => edge.images.all (imageReadable policy u)

theorem whole_request_visibility (policy : ReviewPolicy) (u : String) (pr : FilteredPull) :
    requestVisible policy u pr = true ↔ hasEvidence pr = true ∧
      ∀ rev ∈ revisions pr, ∀ e ∈ rev, ∀ i, i ∈ e.oldImages ∨ i ∈ e.newImages →
        readable policy.current u i.path = true ∧ historyAllows policy u i = true := by
  simp only [requestVisible, Bool.and_eq_true, List.all_eq_true, RevisionEdge.images,
    List.mem_append, imageReadable]

theorem hidden_edge_hides_entire_pr (policy : ReviewPolicy) (u : String) (pr : FilteredPull)
    (rev : Revision) (e : RevisionEdge) (i : RevisionImage)
    (recorded : rev ∈ revisions pr) (edge : e ∈ rev) (image : i ∈ e.oldImages ∨ i ∈ e.newImages)
    (hidden : imageReadable policy u i = false) : requestVisible policy u pr = false := by
  apply Bool.eq_false_iff.mpr
  intro h
  obtain ⟨now, thenRead⟩ := ((whole_request_visibility policy u pr).mp h).2 rev recorded e edge i image
  simp [imageReadable, now, thenRead] at hidden

theorem frozen_revocation_hides_request (policy : ReviewPolicy) (u : String) (pr : FilteredPull)
    (frozen : pr.mode = .frozen) (rev : Revision) (e : RevisionEdge) (i : RevisionImage)
    (recorded : rev ∈ pr.history) (edge : e ∈ rev) (image : i ∈ e.oldImages ∨ i ∈ e.newImages)
    (revoked : (resolveFile policy.current u i.path).canRead = false) :
    requestVisible policy u pr = false := by
  apply hidden_edge_hides_entire_pr policy u pr rev e i (by simpa [revisions, frozen]) edge image
  simp [imageReadable, readable, revoked]

theorem lost_history_hides_request (policy : ReviewPolicy) (u : String) (pr : FilteredPull)
    (frozen : pr.mode = .frozen) (rev : Revision) (e : RevisionEdge) (i : RevisionImage)
    (recorded : rev ∈ pr.history) (edge : e ∈ rev) (image : i ∈ e.oldImages ∨ i ∈ e.newImages)
    (lost : policy.reachable i.state i.rank = false ∨
      visibleAt policy.states u i.path (retainedMoves policy.states u policy.moves)
        i.state i.rank = false) :
    requestVisible policy u pr = false := by
  apply hidden_edge_hides_entire_pr policy u pr rev e i (by simpa [revisions, frozen]) edge image
  rcases lost with h | h <;> simp [imageReadable, historyAllows, h]

/-- Replay the reviewed delta onto the target. An existing target leaf
must be visible in the target projection. A creation has no old image.
The candidate contains the result of combining with the target. -/
def mergeReplay (policy : ReviewPolicy) (u : String) (latest : Revision)
    (targetVisible : Path → Bool) (target candidate : Tree) : Tree :=
  fun p =>
    let inScope := (latest.flatMap RevisionEdge.images).any (fun i => i.path == p)
    if inScope && ((target p).isNone || targetVisible p) then
      replaySplice policy.current u target candidate p
    else target p

theorem merge_preserves_hidden_files (policy : ReviewPolicy) (u : String) (latest : Revision)
    (targetVisible : Path → Bool) (target candidate : Tree) (p : Path)
    (hidden : readable policy.current u p = false ∨
      (target p ≠ none ∧ targetVisible p = false)) :
    mergeReplay policy u latest targetVisible target candidate p = target p := by
  rcases hidden with denied | ⟨existsOld, invisible⟩
  · have noWrite : (resolveFile policy.current u p).canWrite = false := by
      unfold readable at denied
      revert denied
      cases resolveFile policy.current u p <;> decide
    simp [mergeReplay, replay_preserves_hidden_subtrees _ _ _ _ _ noWrite]
  · simp [mergeReplay, invisible, existsOld]

/-- prepare_pull checks the entire current revision for write permission,
then checks each generated commit against the evidence. Earlier revisions
need only remain readable. -/
def writableRevision (policy : ReviewPolicy) (u : String) (latest : Revision) : Bool :=
  (latest.flatMap RevisionEdge.images).all fun i =>
    let role := resolveFile policy.current u i.path
    role.canWrite && (!isMetadataPath i.path || role == .admin)

def reviewedChanges (latest : Revision) (generated : List PushCommit) : Bool :=
  generated.all fun c => !c.ops.isEmpty && c.ops.all fun op =>
    (latest.flatMap RevisionEdge.images).any fun i => i.path == op.path

/-- Only use candidate bytes for paths listed in the checked diffs.
Unchanged leaves are supplied by the target itself. -/
def checkedCandidate (generated : List PushCommit) (target candidate : Tree) : Tree :=
  fun p => if generated.any (fun c => c.ops.any (fun op => op.path == p)) then candidate p
    else target p

/-- A changed branch or policy tip invalidates the prepared write. -/
def publishRevision (policy : ReviewPolicy) (u : String) (pr : FilteredPull)
    (observed : ReviewedTips) (branch : BranchKind) (generated : List PushCommit)
    (targetVisible : Path → Bool) (target candidate : Tree) : Option Tree :=
  match pr.mode with
  | .frozen => none
  | .live latest =>
    if observed = pr.reviewed ∧ requestVisible policy u pr = true ∧
        writableRevision policy u latest = true ∧ generated ≠ [] ∧
        reviewedChanges latest generated = true ∧ checkPush branch policy.current u generated = true then
      some (mergeReplay policy u latest targetVisible target
        (checkedCandidate generated target candidate))
    else none

theorem published_revision_matches_review (policy : ReviewPolicy) (u : String) (pr : FilteredPull)
    (observed : ReviewedTips) (branch : BranchKind) (generated : List PushCommit)
    (targetVisible : Path → Bool) (target candidate result : Tree)
    (published : publishRevision policy u pr observed branch generated targetVisible target candidate =
      some result) :
    observed.source = pr.reviewed.source ∧ observed.target = pr.reviewed.target ∧
    observed.main = pr.reviewed.main := by
  unfold publishRevision at published
  split at published
  · contradiction
  · split at published
    · rename_i h
      simp [h.1]
    · contradiction

theorem published_merge_preserves_hidden_files (policy : ReviewPolicy) (u : String)
    (pr : FilteredPull) (observed : ReviewedTips) (branch : BranchKind) (generated : List PushCommit)
    (targetVisible : Path → Bool) (target candidate result : Tree) (p : Path)
    (published : publishRevision policy u pr observed branch generated targetVisible target candidate =
      some result)
    (hidden : readable policy.current u p = false ∨
      (target p ≠ none ∧ targetVisible p = false)) :
    result p = target p := by
  unfold publishRevision at published
  split at published
  · contradiction
  · split at published
    · rw [← Option.some.inj published]
      exact merge_preserves_hidden_files _ _ _ _ _ _ _ hidden
    · contradiction

end GitFacet
