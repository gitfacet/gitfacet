import GitFacet.Projection

namespace GitFacet

/-- Component paths represent normalized native rules. A directory inclusion
has an implicit trailing slash, an exclusion is bare (D23). -/
structure CompiledRule where
  include_dirs : List Path
  include_files : List Path
  exclude_paths : List Path
  deriving Repr

def dirCells (a : Acl) : List Path := [] :: a.perms.map Prod.fst

def fileCells (a : Acl) : List Path :=
  a.perms.flatMap fun (d, rules) => rules.files.map fun (name, _) => d ++ [name]

/-- At each cell the incoming open item is determined by the containing
directory. Intermediate directories without a policy inherit unchanged. -/
def incoming (a : Acl) (u : String) (p : Path) : Bool :=
  !p.isEmpty && (resolveDir a u (parentDir p)).canRead

def compileAcl (a : Acl) (u : String) : CompiledRule where
  include_dirs := (dirCells a).filter fun d => !incoming a u d && (resolveDir a u d).canRead
  include_files := (fileCells a).filter fun p => !incoming a u p && (resolveFile a u p).canRead
  exclude_paths :=
    ((dirCells a).filter fun d => incoming a u d && !(resolveDir a u d).canRead) ++
    ((fileCells a).filter fun p => incoming a u p && !(resolveFile a u p).canRead)

/-- Scanning prefixes from shortest to longest implements native longest
prefix precedence. Exclusion wins a tie. A deeper grant can reopen a cell. -/
def enterCell (r : CompiledRule) (openItem : Bool) (d : Path) : Bool :=
  !r.exclude_paths.contains d && (r.include_dirs.contains d || openItem)

def dirMatch (r : CompiledRule) (d : Path) : Bool :=
  (dirChain d).foldl (enterCell r) false

def matchesCompiled (r : CompiledRule) (p : Path) : Bool :=
  !r.exclude_paths.contains p && (r.include_files.contains p || dirMatch r (parentDir p))

theorem exact_exclusion_wins (r : CompiledRule) (p : Path) (h : p ∈ r.exclude_paths) :
    matchesCompiled r p = false := by simp [matchesCompiled, h]

/-- A Git leaf cannot simultaneously be a policy directory, and none of
its directories can be a file override. Without this file/directory
condition D23 intentionally denies some hypothetical file replacements. -/
def WellFormedLeaf (a : Acl) (p : Path) : Prop :=
  p ∉ dirCells a ∧ ∀ d, d <+: parentDir p → d ∉ fileCells a

theorem chain_step (d : Path) (x : String) :
    dirChain (d ++ [x]) = dirChain d ++ [d ++ [x]] := by
  unfold dirChain
  rw [List.range_succ, List.map_append]
  simp only [List.map_singleton, List.take_length]
  simp only [List.length_append, List.length_singleton]
  congr 1
  apply List.map_congr_left
  intro i hi
  exact List.take_append_of_le_length (Nat.le_of_lt_succ (List.mem_range.mp hi))

theorem dirMatch_step (r : CompiledRule) (d : Path) (x : String) :
    dirMatch r (d ++ [x]) = enterCell r (dirMatch r d) (d ++ [x]) := by
  simp [dirMatch, chain_step]

theorem lookup_member {α β : Type} [BEq α] [LawfulBEq α] {xs : List (α × β)}
    {k : α} {v : β} (h : xs.lookup k = some v) : (k,v) ∈ xs := by
  obtain ⟨l, r, eq, _⟩ := List.lookup_eq_some_iff.mp h
  simp [eq]

theorem no_dir_cell (a : Acl) (u : String) (d : Path) (x : String)
    (h : d ++ [x] ∉ dirCells a) : resolveDir a u (d ++ [x]) = resolveDir a u d := by
  have missing : a.perms.lookup (d ++ [x]) = none := by
    cases e : a.perms.lookup (d ++ [x]) with
    | none => rfl
    | some v => exact False.elim (h (List.mem_cons_of_mem _ (List.mem_map.mpr
        ⟨_, lookup_member e, rfl⟩)))
  simp [resolveDir, folderScopes, chain_step, missing]

theorem no_file_cell (a : Acl) (u : String) (d : Path) (x : String)
    (h : d ++ [x] ∉ fileCells a) :
    (resolveFile a u (d ++ [x])).canRead = (resolveDir a u d).canRead := by
  have missing : (a.perms.lookup d).bind (fun rules => rules.files.lookup x) = none := by
    cases e : a.perms.lookup d with
    | none => rfl
    | some v =>
      simp only [Option.bind_some]
      cases f : v.files.lookup x with
      | none => rfl
      | some s => exact False.elim (h (List.mem_flatMap.mpr
          ⟨_, lookup_member e, List.mem_map.mpr ⟨_, lookup_member f, rfl⟩⟩))
  simp [resolveFile, parentDir, baseName, List.getLast?_append, missing, Option.elim]
  cases isService a u <;> cases resolveDir a u d <;> rfl

theorem compile_directory (a : Acl) (u : String) (d : Path)
    (wf : ∀ q, q <+: d → q ∉ fileCells a) :
    dirMatch (compileAcl a u) d = (resolveDir a u d).canRead := by
  obtain ⟨xs, rfl⟩ : ∃ xs : Path, d = xs.reverse := ⟨d.reverse, by simp⟩
  induction xs with
  | nil =>
    simp [dirMatch, dirChain, enterCell, compileAcl, incoming, dirCells, List.range_succ]
  | cons x xs ih =>
    rw [List.reverse_cons] at wf ⊢
    have prev := ih fun q h => wf q (h.trans (List.prefix_append _ _))
    have leaf := wf _ (List.prefix_refl _)
    rw [dirMatch_step, prev]
    by_cases cell : xs.reverse ++ [x] ∈ dirCells a
    · simp [enterCell, compileAcl, leaf, cell, incoming, parentDir]
      <;> cases (resolveDir a u xs.reverse).canRead <;>
        cases (resolveDir a u (xs.reverse ++ [x])).canRead <;> decide
    · simp [enterCell, compileAcl, leaf, cell, no_dir_cell a u _ _ cell]

theorem compile_equiv_resolve (a : Acl) (u : String) (p : Path) (wf : WellFormedLeaf a p) :
    matchesCompiled (compileAcl a u) p = (resolveFile a u p).canRead := by
  obtain ⟨nd, dirs⟩ := wf
  have ne : p ≠ [] := by intro e; exact nd (by simp [e, dirCells])
  rw [matchesCompiled, compile_directory _ _ _ dirs]
  by_cases cell : p ∈ fileCells a
  · simp [compileAcl, nd, cell, incoming, ne]
    <;> cases (resolveDir a u (parentDir p)).canRead <;>
      cases (resolveFile a u p).canRead <;> decide
  · obtain ⟨x, hx⟩ : ∃ x, p.getLast? = some x := ⟨_, List.getLast?_eq_some_getLast ne⟩
    obtain ⟨d, rfl⟩ := List.getLast?_eq_some_iff.mp hx
    simp [compileAcl, nd, cell, parentDir, no_file_cell a u d x cell]

/-- D23 can close additional cells on a file/directory collision. Even
without the consistency hypothesis needed for completeness, an open
directory must have a readable role. -/
theorem compile_directory_sound (a : Acl) (u : String) (d : Path)
    (visible : dirMatch (compileAcl a u) d = true) : (resolveDir a u d).canRead = true := by
  obtain ⟨xs, rfl⟩ : ∃ xs : Path, d = xs.reverse := ⟨d.reverse, by simp⟩
  induction xs with
  | nil =>
    simpa [dirMatch, dirChain, enterCell, compileAcl, incoming, dirCells, List.range_succ]
      using visible
  | cons x xs ih =>
    rw [List.reverse_cons, dirMatch_step] at visible
    rw [List.reverse_cons]
    obtain ⟨allowed, opened⟩ := Bool.and_eq_true_iff.mp visible
    rcases Bool.or_eq_true_iff.mp opened with localGrant | inherited
    · exact (Bool.and_eq_true_iff.mp
        (List.mem_filter.mp (List.contains_iff_mem.mp localGrant)).2).2
    · have parent := ih inherited
      by_cases cell : xs.reverse ++ [x] ∈ dirCells a
      · apply Classical.byContradiction
        intro denied
        replace denied := Bool.eq_false_iff.mpr denied
        simp [compileAcl, incoming, parentDir, cell, parent, denied] at allowed
      · rwa [no_dir_cell a u _ _ cell]

/-- Every nonempty path is safe, including hypothetical replacements of
directories by files. Only the reverse implication needs WellFormedLeaf. -/
theorem compile_sound (a : Acl) (u : String) (p : Path) (nonempty : p ≠ [])
    (visible : matchesCompiled (compileAcl a u) p = true) :
    (resolveFile a u p).canRead = true := by
  obtain ⟨allowed, opened⟩ := Bool.and_eq_true_iff.mp visible
  rcases Bool.or_eq_true_iff.mp opened with localGrant | inherited
  · exact (Bool.and_eq_true_iff.mp
      (List.mem_filter.mp (List.contains_iff_mem.mp localGrant)).2).2
  · have parent := compile_directory_sound _ _ _ inherited
    by_cases cell : p ∈ fileCells a
    · apply Classical.byContradiction
      intro denied
      replace denied := Bool.eq_false_iff.mpr denied
      simp [compileAcl, incoming, nonempty, cell, parent, denied] at allowed
    · obtain ⟨d, eq⟩ := List.getLast?_eq_some_iff.mp (List.getLast?_eq_some_getLast nonempty)
      rw [eq] at cell parent ⊢
      simpa [parentDir, no_file_cell a u _ _ cell] using parent

theorem compile_complete (a : Acl) (u : String) (p : Path) (wf : WellFormedLeaf a p) :
    (resolveFile a u p).canRead = true → matchesCompiled (compileAcl a u) p = true := by
  rw [compile_equiv_resolve a u p wf]; exact id

/-- Conservative descendant check. Use the directory state directly:
a literal probe named "_" can itself be an excluded file. -/
def hasVisibleDescendant (r : CompiledRule) (d : Path) : Bool :=
  (d.isEmpty && (!r.include_dirs.isEmpty || !r.include_files.isEmpty)) ||
    dirMatch r d || r.include_dirs.any (fun q => below d q && dirMatch r q) ||
    r.include_files.any (fun q => below d q && matchesCompiled r q)

theorem closed_subtree (r : CompiledRule) (d : Path) (closed : dirMatch r d = false)
    (noGrant : ∀ q ∈ r.include_dirs, below d q = true → dirMatch r q = false) (tail : Path) :
    dirMatch r (d ++ tail) = false := by
  obtain ⟨xs, rfl⟩ : ∃ xs : Path, tail = xs.reverse := ⟨tail.reverse, by simp⟩
  induction xs with
  | nil => simpa
  | cons x xs ih =>
    rw [List.reverse_cons]
    by_cases h : d ++ (xs.reverse ++ [x]) ∈ r.include_dirs
    · exact noGrant _ h (by simp [below, List.isPrefixOf_iff_prefix])
    · rw [← List.append_assoc, dirMatch_step, ih]
      simp [enterCell, h]

theorem excluded_directory_wins (r : CompiledRule) (d tail : Path) (name : String)
    (excluded : d ∈ r.exclude_paths)
    (noGrant : ∀ q ∈ r.include_dirs, below d q = false)
    (noFile : (d ++ tail) ++ [name] ∉ r.include_files) :
    matchesCompiled r ((d ++ tail) ++ [name]) = false := by
  have closed : dirMatch r d = false := by
    by_cases h : d = []
    · subst d
      simp [dirMatch, dirChain, List.range_succ, enterCell, excluded]
    · obtain ⟨p, eq⟩ := List.getLast?_eq_some_iff.mp (List.getLast?_eq_some_getLast h)
      rw [eq, dirMatch_step]
      simp [enterCell, ← eq, excluded]
  have noOpen : ∀ q ∈ r.include_dirs, below d q = true → dirMatch r q = false := by
    intro q h sub
    simp [noGrant q h] at sub
  simp [matchesCompiled, parentDir, -List.append_assoc, noFile, closed_subtree r d closed noOpen tail]

theorem descendant_pruning_sound (r : CompiledRule) (d p : Path)
    (pruned : hasVisibleDescendant r d = false) (sub : below d p = true) :
    matchesCompiled r p = false := by
  simp [hasVisibleDescendant] at pruned
  by_cases noFile : p ∈ r.include_files
  · exact pruned.2 p noFile sub
  simp [below, List.isPrefixOf_iff_prefix] at sub
  obtain ⟨⟨tail, rfl⟩, ne⟩ := sub
  have nonempty : tail ≠ [] := by intro h; simp [h] at ne
  simp [matchesCompiled, noFile, parentDir, List.dropLast_append_of_ne_nil nonempty,
    closed_subtree r d pruned.1.1.2 pruned.1.2]

/-- Lift the leaf proof to the extensional tree used by the DAG engine.
Only paths actually present in the input require file/directory consistency. -/
theorem compiled_projection_eq_filterTree (a : Acl) (u : String) (t : Tree)
    (wf : ∀ p, t p ≠ none → WellFormedLeaf a p) :
    (fun p => if matchesCompiled (compileAcl a u) p then t p else none) = filterTree a u t := by
  funext p
  by_cases absent : t p = none
  · simp [filterTree, absent]
  · simp [filterTree, readable, compile_equiv_resolve a u p (wf p absent)]
    rfl

end GitFacet
