import GitFacet.Projection
import GitFacet.Compile

namespace GitFacet

/-- Nodes are supplied in parent-before-child order. Upstream identifiers
index the input trees. Only the retained metadata goes into a rewritten
commit, along with its filtered tree and ordered facet parents. -/
structure DagNode where
  id : Nat
  parents : List Nat
  start : Option Nat
  metadata : String

def Topological (nodes : List DagNode) : Prop :=
  (nodes.map DagNode.id).Nodup ∧ ∀ before n after, nodes = before ++ n :: after →
    ∀ p ∈ n.parents, p ∈ before.map DagNode.id

/-- Symbolic Git objects, compared by content, without any assumption about
hash collisions. Sharing a parent corresponds to sharing its Git object. -/
inductive FacetCommit where
  | make (metadata : String) (tree : Tree) (parents : List FacetCommit)

def FacetCommit.tree : FacetCommit → Tree
  | .make _ t _ => t

inductive Ancestor : FacetCommit → FacetCommit → Prop where
  | refl (a) : Ancestor a a
  | step {a b m t ps} : Ancestor a b → b ∈ ps → Ancestor a (.make m t ps)

theorem ancestor_trans {a b c : FacetCommit} (ab : Ancestor a b) (bc : Ancestor b c) :
    Ancestor a c := by
  induction bc with
  | refl => exact ab
  | step _ mem ih => exact .step ih mem

theorem ancestor_size {a b : FacetCommit} (ab : Ancestor a b) :
    a = b ∨ sizeOf a < sizeOf b := by
  induction ab with
  | refl => exact Or.inl rfl
  | step _ mem ih =>
    right
    have lt := List.sizeOf_lt_of_mem mem
    simp only [FacetCommit.make.sizeOf_spec]
    rcases ih with rfl | _ <;> omega

noncomputable section
open Classical

def simplifyParents (ps : List FacetCommit) : List FacetCommit :=
  ps.eraseDups.filter fun a => decide (∀ b ∈ ps, Ancestor a b → a = b)

/-- A maximal reachable parent exists: choose one of greatest structural
size among the candidates containing the requested ancestor. -/
theorem simplify_preserves_reachability (ps : List FacetCommit) (x : FacetCommit) :
    (∃ p ∈ simplifyParents ps, Ancestor x p) ↔ ∃ p ∈ ps, Ancestor x p := by
  constructor
  · rintro ⟨p, hp, hx⟩
    exact ⟨p, List.mem_eraseDups.mp (List.mem_filter.mp hp).1, hx⟩
  · rintro ⟨p, hp, hx⟩
    let candidates := ps.filter fun q => decide (Ancestor x q)
    let sizes := candidates.map sizeOf
    have mem : sizeOf p ∈ sizes := List.mem_map.mpr ⟨p, by simp [candidates, hp, hx], rfl⟩
    cases h : sizes.max? with
    | none => simp [List.max?_eq_none_iff.mp h] at mem
    | some m =>
      obtain ⟨hm, maxSize⟩ := List.max?_eq_some_iff.mp h
      obtain ⟨q, hq, rfl⟩ := List.mem_map.mp hm
      simp only [candidates, List.mem_filter, decide_eq_true_eq] at hq
      refine ⟨q, ?_, hq.2⟩
      simp only [simplifyParents, List.mem_filter, List.mem_eraseDups, decide_eq_true_eq]
      refine ⟨hq.1, ?_⟩
      intro b hb anc
      have le := maxSize (sizeOf b) (List.mem_map.mpr
        ⟨b, by simp [candidates, hb, ancestor_trans hq.2 anc], rfl⟩)
      exact (ancestor_size anc).resolve_right (Nat.not_lt.mpr le)

/-- One entry per upstream commit, including suppressed commits. -/
structure Projected where
  active : Nat
  filtered : Tree
  tip : Option FacetCommit

abbrev ProjectionState := List (Nat × Projected)

def selectRule (s : ProjectionState) (boundary : Nat) (n : DagNode) : Nat :=
  activeRuleIndex (n.parents.map fun p => (s.lookup p).map Projected.active) n.start boundary

/-- An empty tree survives only with a visible rule and a projected
parent. A one-parent commit with an unchanged tree inherits that tip. -/
def emit (n : DagNode) (tree : Tree) (visible : Bool) (parents : List FacetCommit) :
    Option FacetCommit :=
  if tree = (fun _ => none) ∧ (visible = false ∨ parents = []) then none
  else match parents with
    | [p] => if tree = p.tree then some p else some (.make n.metadata tree parents)
    | _ => some (.make n.metadata tree parents)

structure DagInput where
  user : String
  rules : Nat → Acl
  trees : Nat → Tree

def DagInput.includes (g : DagInput) (idx : Nat) : Bool :=
  let r := compileAcl (g.rules idx) g.user
  !r.include_dirs.isEmpty || !r.include_files.isEmpty

def projectNode (g : DagInput) (s : ProjectionState) (n : DagNode) (idx : Nat) : Projected :=
  let t := filterTree (g.rules idx) g.user (g.trees n.id)
  let parents := n.parents.filterMap fun k => (s.lookup k).bind Projected.tip
  ⟨idx, t, emit n t (g.includes idx) (simplifyParents parents)⟩

def projectStep (g : DagInput) (s : ProjectionState) (n : DagNode) : ProjectionState :=
  (n.id, projectNode g s n (selectRule s 0 n)) :: s

def rebuild (g : DagInput) (nodes : List DagNode) : ProjectionState :=
  nodes.foldl (projectStep g) []

/-- Topological order ensures that every parent has a result, even if it
emitted no commit. The selected rule dominates each such result. -/
theorem active_rule_reachable_max (g : DagInput) (nodes before after : List DagNode)
    (n : DagNode) (topo : Topological nodes) (position : nodes = before ++ n :: after)
    (p : Nat) (parent : p ∈ n.parents) :
    ∃ r, (rebuild g before).lookup p = some r ∧
      r.active ≤ selectRule (rebuild g before) 0 n := by
  have keys : ∀ (xs : List DagNode) (s : ProjectionState),
      (xs.foldl (projectStep g) s).map Prod.fst = (xs.map DagNode.id).reverse ++ s.map Prod.fst := by
    intro xs
    induction xs with
    | nil => simp
    | cons x xs ih =>
      intro s
      rw [List.foldl_cons, ih]
      simp [projectStep]
  have present : p ∈ (rebuild g before).map Prod.fst := by
    simpa [rebuild, keys] using topo.2 before n after position p parent
  cases found : (rebuild g before).lookup p with
  | none =>
    obtain ⟨entry, mem, eq⟩ := List.mem_map.mp present
    have ne := List.lookup_eq_none_iff.mp found entry mem
    simp [eq] at ne
  | some r =>
    refine ⟨r, rfl, ?_⟩
    have bound := active_rule_max_parent
      (n.parents.map fun k => ((rebuild g before).lookup k).map Projected.active) n.start 0
      (((rebuild g before).lookup p).map Projected.active) (List.mem_map_of_mem parent)
    simpa [found, selectRule] using bound

/-- Agreement is required only for the rule selected at this node of the
left walk. Parents, metadata and policy are shared. The conclusion includes
every intermediate tree and every suppressed or rewritten tip. -/
theorem dag_projection_noninterference (g : DagInput) (alt : Nat → Tree) (nodes : List DagNode)
    (agree : ∀ before n after, nodes = before ++ n :: after →
      ∀ p, readable (g.rules (selectRule (rebuild g before) 0 n)) g.user p = true →
        g.trees n.id p = alt n.id p) :
    rebuild g nodes = rebuild {g with trees := alt} nodes := by
  obtain ⟨xs, rfl⟩ : ∃ xs : List DagNode, nodes = xs.reverse := ⟨nodes.reverse, by simp⟩
  induction xs with
  | nil => rfl
  | cons n xs ih =>
    rw [List.reverse_cons] at agree ⊢
    have prev := ih (by
      intro before m after eq
      apply agree before m (after ++ [n])
      simp [eq])
    have same := projection_noninterference _ _ _ _ (agree xs.reverse n [] rfl)
    simp only [rebuild, List.foldl_append, List.foldl_cons, List.foldl_nil] at prev same ⊢
    rw [← prev]
    simp only [projectStep, projectNode, DagInput.includes, same]

/-- At the cut, the checkpoint supplies the mapped tips. Rule selection
sees only the delta and one boundary index, as in project.rs. -/
def incremental (g : DagInput) (cp : ProjectionState) (boundary : Nat)
    (delta : List DagNode) : ProjectionState :=
  (delta.foldl (fun recent n =>
    (n.id, projectNode g (recent ++ cp) n (selectRule recent boundary n)) :: recent) []) ++ cp

/-- For every edge entering the delta from outside, the checkpoint must
contain a projected result with the common boundary index. Multi-period
forks without such a boundary require a rebuild. -/
def ValidBoundary (cp : ProjectionState) (boundary : Nat) (delta : List DagNode) : Prop :=
  ∀ before n after, delta = before ++ n :: after → ∀ p ∈ n.parents,
    p ∉ before.map DagNode.id → ∃ r, cp.lookup p = some r ∧ r.active = boundary

theorem resume_rule (recent cp : ProjectionState) (boundary : Nat) (n : DagNode)
    (cut : ∀ p ∈ n.parents, recent.lookup p = none →
      ∃ r, cp.lookup p = some r ∧ r.active = boundary) :
    selectRule recent boundary n = selectRule (recent ++ cp) 0 n := by
  unfold selectRule activeRuleIndex
  rw [List.map_map, List.map_map]
  suffices eq : n.parents.map (fun p => ((recent.lookup p).map Projected.active).getD boundary) =
      n.parents.map (fun p => (((recent ++ cp).lookup p).map Projected.active).getD 0) by
    simp only [Function.comp_def, eq]
  apply List.map_congr_left
  intro p mem
  rw [List.lookup_append]
  cases h : recent.lookup p with
  | none =>
    obtain ⟨r, hr, hactive⟩ := cut p mem h
    simp [hr, hactive]
  | some => rfl

theorem incremental_eq_rebuild (g : DagInput) (prior delta : List DagNode)
    (cp : ProjectionState) (boundary : Nat) (checkpoint : cp = rebuild g prior)
    (valid : ValidBoundary cp boundary delta) :
    incremental g cp boundary delta = rebuild g (prior ++ delta) := by
  let step := fun (recent : ProjectionState) (n : DagNode) =>
    (n.id, projectNode g (recent ++ cp) n (selectRule recent boundary n)) :: recent
  have walk : ∀ (rest before : List DagNode) (recent : ProjectionState),
      delta = before ++ rest →
      (∀ p ∈ before.map DagNode.id, recent.lookup p ≠ none) →
      rest.foldl step recent ++ cp = rest.foldl (projectStep g) (recent ++ cp) := by
    intro rest
    induction rest with
    | nil => intros; rfl
    | cons n rest ih =>
      intro before recent splitAt covered
      have rule := resume_rule recent cp boundary n (fun p mem missing =>
        valid before n rest splitAt p mem (fun h => covered p h missing))
      have next : step recent n ++ cp = projectStep g (recent ++ cp) n := by
        simp only [step, projectStep, rule, List.cons_append]
      rw [List.foldl_cons, List.foldl_cons, ← next]
      apply ih (before ++ [n]) (step recent n) (by simp [splitAt])
      intro p hp
      simp only [List.map_append, List.map_singleton, List.mem_append, List.mem_singleton] at hp
      by_cases h : p = n.id
      · simp [step, h]
      · simp [step, List.lookup_cons, beq_eq_false_iff_ne.mpr h, covered p (hp.resolve_right h)]
  rw [show rebuild g (prior ++ delta) = delta.foldl (projectStep g) cp by
    simp [rebuild, checkpoint]]
  exact walk delta [] [] rfl (by simp)

end

/-- Each changed path sets the bits for itself and every containing
directory. The filter can over-report. It may never miss a changed key. -/
def BloomSound (mayChange : Path → Bool) (old new : Tree) : Prop :=
  ∀ p, old p ≠ new p → ∀ key, key <+: p → mayChange key = true

theorem bloom_negative_preserves_projection (g : DagInput) (n : DagNode) (parent : Nat)
    (single : n.parents = [parent]) (rule : Nat → Nat) (same : rule n.id = rule parent)
    (keys : List Path) (mayChange : Path → Bool)
    (coverage : ∀ p, readable (g.rules (rule n.id)) g.user p = true →
      ∃ k ∈ keys, k <+: p)
    (sound : ∀ p ∈ n.parents, BloomSound mayChange (g.trees p) (g.trees n.id))
    (negative : keys.all (fun k => !mayChange k) = true) :
    filterTree (g.rules (rule parent)) g.user (g.trees parent) =
    filterTree (g.rules (rule n.id)) g.user (g.trees n.id) := by
  rw [← same]
  apply projection_noninterference
  intro path visible
  obtain ⟨k, mem, sub⟩ := coverage path visible
  apply Classical.byContradiction
  intro changed
  have hit := sound parent (by simp [single]) path changed k sub
  have miss := List.all_eq_true.mp negative k mem
  simp [hit] at miss

/-- One digit per lowercase hexadecimal character of a canonical SHA-1 key. -/
abbrev HexDigits (n : Nat) := Fin n → Fin 16
abbrev Fanout := HexDigits 2 × HexDigits 38

def split (oid : HexDigits 40) : Fanout :=
  (fun i => oid (Fin.castAdd 38 i), fun i => oid (Fin.natAdd 2 i))

def rejoin (parts : Fanout) : HexDigits 40 :=
  Fin.addCases (motive := fun _ => Fin 16) parts.1 parts.2

theorem fanout_roundtrip (oid : HexDigits 40) : rejoin (split oid) = oid := by
  funext i
  refine Fin.addCases (m := 2) (n := 38) (motive := fun j => rejoin (split oid) j = oid j)
    (fun j => ?_) (fun j => ?_) i
  · exact Fin.addCases_left j
  · exact Fin.addCases_right j

theorem fanout_inverse (parts : Fanout) : split (rejoin parts) = parts := by
  apply Prod.ext
  · funext i; simp [split, rejoin]
  · funext i; simp [split, rejoin]

/-- The order on fixed-width raw OIDs is the order on their unsigned
big-endian values. Both batch reduction and combining with the saved blob
retain the smaller source representative for a given key. -/
abbrev RawOid := Fin (2 ^ 160)
def mappingReduce (x y : RawOid) : RawOid :=
  ⟨min x.val y.val, Nat.lt_of_le_of_lt (Nat.min_le_left _ _) x.isLt⟩

theorem mapping_reduce_commutative (x y : RawOid) : mappingReduce x y = mappingReduce y x := by
  apply Fin.ext
  exact Nat.min_comm _ _

theorem mapping_reduce_associative (x y z : RawOid) :
    mappingReduce (mappingReduce x y) z = mappingReduce x (mappingReduce y z) := by
  apply Fin.ext
  exact Nat.min_assoc _ _ _

theorem mapping_reduce_permutation (xs ys : List RawOid) (permutation : xs.Perm ys)
    (saved : RawOid) : xs.foldl mappingReduce saved = ys.foldl mappingReduce saved := by
  induction permutation generalizing saved with
  | nil => rfl
  | cons _ _ ih => exact ih _
  | swap a b _ =>
    simp only [List.foldl_cons, mapping_reduce_associative, mapping_reduce_commutative a b]
  | trans _ _ left right => exact (left saved).trans (right saved)

end GitFacet
