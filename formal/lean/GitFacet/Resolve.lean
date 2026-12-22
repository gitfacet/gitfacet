import GitFacet.Model

namespace GitFacet

def normalizeIssuer (s : String) : String :=
  String.ofList ((s.toList.reverse.dropWhile (· == '/')).reverse)

def issuerMatches (iss : String) (e : DirectoryEntry) : Bool :=
  e.iss.all fun want => normalizeIssuer want == normalizeIssuer iss

def subjectMatch (c : Claimed) (iss : String) (e : DirectoryEntry) : Bool :=
  decide (e.kind = if c.machine then .service else .user) &&
    e.sub == some c.subject && issuerMatches iss e

def emailMatch (c : Claimed) (iss : String) (e : DirectoryEntry) : Bool :=
  decide (e.kind = .user) && e.sub.isNone && c.email.isSome &&
    e.email == c.email && issuerMatches iss e

def directoryResolve (a : Acl) (c : Claimed) : Resolution :=
  match c.issuer with
  | none => .derived c.derived
  | some iss =>
    match a.directory.find? (subjectMatch c iss) with
    | some e => .bound e
    | none =>
      if c.machine then .unlisted
      else match a.directory.find? (emailMatch c iss) with
        | some e => .pending e
        | none =>
          if a.directory.any (·.name == c.derived) then .nameTaken c.derived else .unlisted

def Resolution.entry? : Resolution → Option DirectoryEntry
  | .bound e | .pending e => some e
  | _ => none

theorem resolved_kind {a : Acl} {c : Claimed} {e : DirectoryEntry}
    (h : (directoryResolve a c).entry? = some e) :
    e.kind = if c.machine then .service else .user := by
  unfold directoryResolve at h
  split at h
  · contradiction
  · split at h
    · rename_i found
      have m := List.find?_some found
      simp only [Resolution.entry?, Option.some.injEq] at h
      subst e
      simp [subjectMatch] at m
      exact m.1.1
    · split at h
      · contradiction
      · rename_i human
        split at h
        · rename_i found
          have m := List.find?_some found
          simp only [Resolution.entry?, Option.some.injEq] at h
          subst e
          simp [emailMatch] at m
          simp [human, m.1.1.1.1]
        · split at h <;> contradiction

theorem machine_never_resolves_user {a : Acl} {c : Claimed} {e : DirectoryEntry}
    (machine : c.machine = true) (h : (directoryResolve a c).entry? = some e) :
    e.kind ≠ .user := by simp [resolved_kind h, machine]

theorem human_never_resolves_service {a : Acl} {c : Claimed} {e : DirectoryEntry}
    (human : c.machine = false) (h : (directoryResolve a c).entry? = some e) :
    e.kind ≠ .service := by simp [resolved_kind h, human]

theorem unlisted_never_resolves (a : Acl) (c : Claimed) (iss : String)
    (issuer : c.issuer = some iss)
    (noSubject : ∀ e ∈ a.directory, subjectMatch c iss e ≠ true)
    (noEmail : c.machine = false → ∀ e ∈ a.directory, emailMatch c iss e ≠ true) :
    directoryResolve a c = .unlisted ∨ directoryResolve a c = .nameTaken c.derived := by
  cases h : c.machine
  · simp [directoryResolve, issuer, List.find?_eq_none.mpr noSubject, h,
      List.find?_eq_none.mpr (noEmail h)]
    by_cases hn : ∃ e ∈ a.directory, e.name = c.derived
    · simp [hn]
    · have hnames : ∀ x ∈ a.directory, x.name ≠ c.derived := by
        intro x hx he
        exact hn ⟨x, hx, he⟩
      exact Or.inl hnames
  · simp [directoryResolve, issuer, List.find?_eq_none.mpr noSubject, h]

def isService (a : Acl) (u : String) : Bool :=
  a.directory.any fun e => e.name == u && e.kind == .service

def matchesPrincipal (groups : List (String × List String)) (u : String) : Principal → Bool
  | .name n => n == u
  | .group g => if g == "all" then !u.isEmpty else (groups.lookup g).getD [] |>.contains u

def applyScope (groups : List (String × List String)) (u : String) (r : Role) (s : Scope) : Role :=
  s.grants.foldl (fun acc g => if matchesPrincipal groups u g.1 then acc.join g.2 else acc)
    (if s.inherit then r else .none)

def cap (service : Bool) (r : Role) : Role :=
  if service && r == .admin then .write else r

def folderScopes (a : Acl) (p : Path) :=
  (dirChain p).filterMap fun d => (a.perms.lookup d).map (·.folder)

def resolveDir (a : Acl) (u : String) (p : Path) : Role :=
  cap (isService a u) ((folderScopes a p).foldl (applyScope a.groups u) .none)

def resolveFile (a : Acl) (u : String) (p : Path) : Role :=
  let d := parentDir p
  let r := resolveDir a u d
  let file := (a.perms.lookup d).bind fun rules => rules.files.lookup (baseName p)
  cap (isService a u) (file.elim r (applyScope a.groups u r))

def scopeAdmins (a : Acl) (s : Scope) : List String :=
  (a.directory.map (·.name)).filter fun u =>
    !isService a u && s.grants.any fun g => g.2 == .admin && matchesPrincipal a.groups u g.1

def repoAdmins (a : Acl) : List String :=
  (a.perms.lookup []).elim [] fun rules => scopeAdmins a rules.folder

theorem cap_service (r : Role) : cap true r ≠ .admin := by cases r <;> decide

theorem service_never_admin_dir (a : Acl) (u : String) (p : Path) (h : isService a u = true) :
    resolveDir a u p ≠ .admin := by
  unfold resolveDir
  rw [h]
  apply cap_service

theorem service_never_admin_file (a : Acl) (u : String) (p : Path) (h : isService a u = true) :
    resolveFile a u p ≠ .admin := by
  simp only [resolveFile, h]
  apply cap_service

theorem service_never_in_repo_admins (a : Acl) (u : String) (h : isService a u = true) :
    u ∉ repoAdmins a := by
  unfold repoAdmins
  cases a.perms.lookup [] <;> simp [Option.elim, scopeAdmins, h]

/-- The two walks may have arbitrary, even different-length prefixes. They share
the reset and the remaining scopes, group membership and the caller's kind. -/
theorem inherit_false_severs_ancestors (a b : Acl) (u : String) (p : Path)
    (before₁ before₂ after : List Scope) (s : Scope) (closed : s.inherit = false)
    (left : folderScopes a p = before₁ ++ s :: after)
    (right : folderScopes b p = before₂ ++ s :: after)
    (groups : a.groups = b.groups) (kind : isService a u = isService b u) :
    resolveDir a u p = resolveDir b u p := by
  simp only [resolveDir, left, right, List.foldl_append, List.foldl_cons, groups, kind]
  simp [applyScope, closed]

def roleAt (a : Acl) (u : String) (p : Path) : EntryKind → Role
  | .file => resolveFile a u p
  | .dir => resolveDir a u p

def visibility (a : Acl) (u : String) (entries : List (Path × EntryKind))
    (p : Path) (k : EntryKind) : Visibility :=
  if (roleAt a u p k).canRead then .full
  else if k == .dir && entries.any (fun e => below p e.1 && (roleAt a u e.1 e.2).canRead)
    then .traverse else .hidden

theorem visibility_consistent_with_read (a : Acl) (u : String) (entries : List (Path × EntryKind))
    (p : Path) (k : EntryKind) :
    (visibility a u entries p k = .full ↔ (roleAt a u p k).canRead = true) ∧
    (visibility a u entries p .dir = .hidden →
      ∀ q, (q, EntryKind.file) ∈ entries → below p q = true → (resolveFile a u q).canRead = false) := by
  constructor
  · unfold visibility
    by_cases hr : (roleAt a u p k).canRead = true
    · simp [hr]
    · simp [hr]
      split <;> simp
  · intro h q mem sub
    unfold visibility at h
    by_cases hr : (roleAt a u p EntryKind.dir).canRead = true
    · simp [hr] at h
    · simp [hr] at h
      have hz := h rfl q EntryKind.file mem sub
      simpa [sub, roleAt] using hz

end GitFacet
