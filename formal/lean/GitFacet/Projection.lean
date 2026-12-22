import GitFacet.Resolve

namespace GitFacet

def readable (a : Acl) (u : String) (p : Path) : Bool :=
  (resolveFile a u p).canRead

def filterTree (a : Acl) (u : String) (t : Tree) : Tree :=
  fun p => if readable a u p then t p else none

theorem projection_noninterference (a : Acl) (u : String) (t₁ t₂ : Tree)
    (agree : ∀ p, readable a u p = true → t₁ p = t₂ p) :
    filterTree a u t₁ = filterTree a u t₂ := by
  funext p
  by_cases h : readable a u p = true
  · simp [filterTree, h, agree p h]
  · simp [filterTree, h]

theorem hidden_path_absent_from_projection (a : Acl) (u : String) (t : Tree) (p : Path) :
    readable a u p = false → filterTree a u t p = none := by
  intro h
  simp [filterTree, h]

theorem retained_path_readable (a : Acl) (u : String) (t : Tree) (p : Path)
    (h : filterTree a u t p = some b) : readable a u p = true := by
  unfold filterTree at h
  split at h
  · assumption
  · contradiction

abbrev History := List (Option Acl)

def bridged (states : History) (u : String) (p : Path) (i : Nat) : Bool :=
  ((states.take i).reverse.findSome? id).any (readable · u p) &&
  ((states.drop (i+1)).findSome? id).any (readable · u p)

/-- D12 uses the nearest valid states, even across a run of invalid commits. -/
def stateRead (states : History) (u : String) (p : Path) (i : Nat) : Bool :=
  match states[i]? with
  | some (some a) => readable a u p
  | some none => bridged states u p i
  | none => false

def denied (states : History) (u : String) (p : Path) :=
  (List.range states.length).filter fun i => !stateRead states u p i

/-- Zero-based start of the final uninterrupted readable suffix. Zero refers
to the first recorded state, even in a truncated history. -/
def periodStart (states : History) (u : String) (p : Path) : Option Nat :=
  if states.getLast?.join.any (readable · u p) then
    some (((denied states u p).max?.map Nat.succ).getD 0)
  else none

theorem revoke_erases_all_history (states : History) (u : String) (p : Path)
    (head : states.getLast?.join.any (readable · u p) = false) :
    periodStart states u p = none := by simp [periodStart, head]

theorem period_excludes_denial (states : History) (u : String) (p : Path) (i n : Nat)
    (hi : i < states.length) (blocked : stateRead states u p i = false)
    (start : periodStart states u p = some n) : i < n := by
  have mem : i ∈ denied states u p := by simp [denied, hi, blocked]
  unfold periodStart at start
  split at start
  · cases h : (denied states u p).max? with
    | none => simp [List.max?_eq_none_iff.mp h] at mem
    | some m =>
      have le := (List.max?_eq_some_iff.mp h).2 i mem
      simp [h] at start
      omega
  · contradiction

/-- D28 inputs are exact renames in chronological order. Rank zero means
the state commit itself. Several renames can share a commit (and rank). -/
structure Move where
  state : Nat
  rank : Nat
  src : Path
  dst : Path
  deriving Repr

def masked (moves : List Move) (p : Path) (i rank : Nat) : Bool :=
  moves.any fun m => m.src == p &&
    (m.state > i || (m.state == i && m.rank > rank))

def visibleAt (states : History) (u : String) (p : Path) (moves : List Move)
    (i rank : Nat) : Bool :=
  i < states.length && (periodStart states u p).any (· ≤ i) && !masked moves p i rank

def retainedMoves (states : History) (u : String) (moves : List Move) : List Move :=
  moves.foldr (fun m later =>
    let before := if m.rank == 0 then m.state else m.state + 1
    if m.state < states.length && !visibleAt states u m.dst later m.state m.rank &&
        (List.range before).any (stateRead states u m.src) then m :: later else later) []

theorem no_exposure_before_grant (states : History) (u : String) (p : Path) (moves : List Move)
    (i rank n : Nat) (start : periodStart states u p = some n) (early : i < n) :
    visibleAt states u p moves i rank = false := by
  simp [visibleAt, start, Nat.not_le.mpr early]

theorem invalid_intermediate_acl_fail_closed (states : History) (u : String) (p : Path)
    (moves : List Move) (i j rank : Nat) (invalid : states[i]? = some none)
    (missing : bridged states u p i = false) (earlier : j ≤ i) :
    visibleAt states u p moves j rank = false := by
  cases h : periodStart states u p with
  | none => simp [visibleAt, h]
  | some n =>
    have hi := (List.getElem?_eq_some_iff.mp invalid).choose
    have lt := period_excludes_denial states u p i n hi (by simp [stateRead, invalid, missing]) h
    exact no_exposure_before_grant states u p moves j rank n h (by omega)

theorem retained_rename_masks_source (states : History) (u : String) (moves : List Move)
    (m : Move) (mem : m ∈ retainedMoves states u moves) (i rank : Nat)
    (prior : i < m.state ∨ (i = m.state ∧ rank < m.rank)) :
    visibleAt states u m.src (retainedMoves states u moves) i rank = false := by
  have mask : masked (retainedMoves states u moves) m.src i rank = true := by
    apply List.any_eq_true.mpr
    exact ⟨m, mem, by simp; omega⟩
  simp [visibleAt, mask]

/-- A missing parent contributes the boundary, a root with no start selects zero. -/
def activeRuleIndex (parents : List (Option Nat)) (start : Option Nat) (boundary : Nat) : Nat :=
  ((parents.map (·.getD boundary) ++ start.toList).max?).getD 0

theorem active_rule_max_parent (parents : List (Option Nat)) (start : Option Nat)
    (boundary : Nat) (r : Option Nat) (mem : r ∈ parents) :
    r.getD boundary ≤ activeRuleIndex parents start boundary := by
  let xs := parents.map (·.getD boundary) ++ start.toList
  have hr : r.getD boundary ∈ xs := List.mem_append_left _ (List.mem_map.mpr ⟨r, mem, rfl⟩)
  change r.getD boundary ≤ xs.max?.getD 0
  cases h : xs.max? with
  | none => simp [List.max?_eq_none_iff.mp h] at hr
  | some n => exact (List.max?_eq_some_iff.mp h).2 _ hr

def replaySplice (a : Acl) (u : String) (uTree cTree : Tree) : Tree :=
  fun p => if (resolveFile a u p).canWrite then cTree p else uTree p

theorem replay_preserves_hidden_subtrees (a : Acl) (u : String) (uTree cTree : Tree) (p : Path)
    (h : (resolveFile a u p).canWrite = false) :
    replaySplice a u uTree cTree p = uTree p := by simp [replaySplice, h]

theorem replay_noninterference_on_hidden (a : Acl) (u : String) (uTree c₁ c₂ : Tree)
    (agree : ∀ p, (resolveFile a u p).canWrite = true → c₁ p = c₂ p) :
    replaySplice a u uTree c₁ = replaySplice a u uTree c₂ := by
  funext p
  unfold replaySplice
  split
  · exact agree p (by assumption)
  · rfl

end GitFacet
