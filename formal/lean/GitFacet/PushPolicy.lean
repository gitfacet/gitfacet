import GitFacet.Resolve

namespace GitFacet

def isOrgPath (p : Path) : Bool := p.head? == some ".org"
def isPermissionsPath (p : Path) : Bool := baseName p == ".permissions"
def isMetadataPath (p : Path) : Bool := isOrgPath p || isPermissionsPath p

structure PushCommit where
  ops : List CommitOp := []
  candidate : Option Acl := none
  deriving Repr

def opAuthorized (a : Acl) (u : String) (op : CommitOp) : Bool :=
  if isOrgPath op.path then (repoAdmins a).contains u
  else if isPermissionsPath op.path then
    (resolveDir a u (parentDir op.path)).rank >= Role.admin.rank
  else
    (resolveFile a u op.path).canWrite &&
      (op.kind != .create || (resolveDir a u (parentDir op.path)).canWrite)

def candidateAcl (a : Acl) (c : PushCommit) : Acl := c.candidate.getD a

def finalAcl (a : Acl) : List PushCommit → Acl
  | [] => a
  | c :: cs => finalAcl (candidateAcl a c) cs

def checkCommit (branch : BranchKind) (a : Acl) (u : String) (c : PushCommit) : Bool :=
  let next := candidateAcl a c
  let authorized := c.ops.all (opAuthorized a u)
  let sideMetadata := branch == .side && c.ops.any (fun op => isMetadataPath op.path)
  let live := !(repoAdmins next).isEmpty
  authorized && !sideMetadata && live

def checkPush (branch : BranchKind) (a : Acl) (u : String) : List PushCommit → Bool
  | [] => !(repoAdmins a).isEmpty
  | c :: cs => !(repoAdmins a).isEmpty &&
      checkCommit branch a u c &&
      checkPush branch (candidateAcl a c) u cs

/-- The ACL used immediately before each commit. -/
def effectiveAcls (branch : BranchKind) (a : Acl) (u : String) : List PushCommit → List Acl
  | [] => []
  | c :: cs =>
    a :: effectiveAcls branch (if checkCommit branch a u c then candidateAcl a c else a) u cs

def confined (branch : BranchKind) (a : Acl) (u : String) : List PushCommit → Bool
  | [] => true
  | c :: cs => c.ops.all (opAuthorized a u) &&
      confined branch (candidateAcl a c) u cs

theorem accepted_push_write_confined (branch : BranchKind) (a : Acl) (u : String)
    (commits : List PushCommit) (accepted : checkPush branch a u commits = true) :
    confined branch a u commits = true := by
  induction commits generalizing a with
  | nil => simp [confined]
  | cons c cs ih =>
    simp [checkPush] at accepted
    have hc : checkCommit branch a u c = true := accepted.1.2
    have ha : c.ops.all (opAuthorized a u) = true := by
      have hparts : (c.ops.all (opAuthorized a u) = true ∧
          (!((branch == .side) && c.ops.any (fun op => isMetadataPath op.path))) = true) ∧
          (!(repoAdmins (candidateAcl a c)).isEmpty = true) := by
        simpa [checkCommit, Bool.and_eq_true] using hc
      exact hparts.1.1
    simp [confined, ha, ih (a := candidateAcl a c) accepted.2]

theorem unauthorized_commit_no_self_elevation (branch : BranchKind) (a : Acl) (u : String)
    (c : PushCommit) (cs : List PushCommit)
    (unauthorized : c.ops.any (fun op => !opAuthorized a u op) = true) :
    checkPush branch a u (c :: cs) = false := by
  have bad : c.ops.all (opAuthorized a u) = false := by
    rw [List.all_eq_false]
    obtain ⟨op, hop, hu⟩ := List.any_eq_true.mp unauthorized
    have hu' : ¬opAuthorized a u op = true := by simpa using hu
    exact ⟨op, hop, hu'⟩
  simp [checkPush, checkCommit, bad]

theorem side_branch_policy_immutable (a : Acl) (u : String) (c : PushCommit) (cs : List PushCommit)
    (touches : c.ops.any (fun op => isMetadataPath op.path) = true) :
    checkPush .side a u (c :: cs) = false := by
  have side : (.side : BranchKind) == .side := by decide
  simp [checkPush, checkCommit, touches, side]

theorem accepted_push_preserves_root_admin (branch : BranchKind) (a : Acl) (u : String)
    (commits : List PushCommit) (accepted : checkPush branch a u commits = true) :
    (repoAdmins a).isEmpty = false := by
  cases commits with
  | nil => simpa [checkPush] using accepted
  | cons c cs =>
    simp [checkPush] at accepted
    simpa using accepted.1.1

theorem accepted_push_preserves_final_root_admin (branch : BranchKind) (a : Acl) (u : String)
    (commits : List PushCommit) (accepted : checkPush branch a u commits = true) :
    (repoAdmins (finalAcl a commits)).isEmpty = false := by
  induction commits generalizing a with
  | nil => simpa [finalAcl, checkPush] using accepted
  | cons c cs ih =>
    simp [checkPush] at accepted
    exact ih (a := candidateAcl a c) accepted.2

theorem unauthorized_commit_freezes_effective_acl (branch : BranchKind) (a : Acl) (u : String)
    (c c₂ : PushCommit) (cs : List PushCommit)
    (unauthorized : c.ops.any (fun op => !opAuthorized a u op) = true) :
    ∃ rest, effectiveAcls branch a u (c :: c₂ :: cs) = a :: a :: rest := by
  have bad : c.ops.all (opAuthorized a u) = false := by
    rw [List.all_eq_false]
    obtain ⟨op, hop, hu⟩ := List.any_eq_true.mp unauthorized
    have hu' : ¬opAuthorized a u op = true := by simpa using hu
    exact ⟨op, hop, hu'⟩
  have hcheck : checkCommit branch a u c = false := by
    simp [checkCommit, bad]
  rw [effectiveAcls]
  have hnext : (if checkCommit branch a u c then candidateAcl a c else a) = a := by
    simp [hcheck]
  rw [hnext]
  refine ⟨effectiveAcls branch
      (if checkCommit branch a u c₂ then candidateAcl a c₂ else a) u cs, ?_⟩
  simp [effectiveAcls]

end GitFacet
