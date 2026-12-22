import Std

namespace GitFacet

/-- Paths are already validated Git components. The empty list is the root. -/
abbrev Path := List String

def pathOf (s : String) : Path := if s.isEmpty then [] else s.splitOn "/"
def pathText (p : Path) := String.intercalate "/" p
def parentDir (p : Path) := p.dropLast
def baseName (p : Path) := p.getLast?.getD ""
def dirChain (p : Path) : List Path := (List.range (p.length + 1)).map (p.take ·)
def below (dir p : Path) : Bool := dir.isPrefixOf p && dir != p

inductive Role where
  | none | read | write | admin
  deriving BEq, DecidableEq, Repr

def Role.rank : Role → Nat
  | .none => 0
  | .read => 1
  | .write => 2
  | .admin => 3

def Role.join (x y : Role) := if x.rank < y.rank then y else x
def Role.canRead (r : Role) : Bool := r != .none
def Role.canWrite (r : Role) : Bool := r.rank >= Role.write.rank

inductive IdentityKind where
  | user | service
  deriving BEq, DecidableEq, Repr

structure DirectoryEntry where
  name : String
  kind : IdentityKind := .user
  iss : Option String := none
  sub : Option String := none
  email : Option String := none
  admin : Bool := false -- retained for legacy input only
  deriving Repr, BEq

structure Claimed where
  issuer : Option String
  subject : String
  email : Option String := none -- verified and lowercased
  derived : String
  machine : Bool := false
  deriving Repr

inductive Resolution where
  | derived (name : String) -- issuerless dev provider, no directory match
  | bound (entry : DirectoryEntry)
  | pending (entry : DirectoryEntry)
  | unlisted
  | nameTaken (name : String)
  deriving Repr, BEq

inductive Principal where
  | name (value : String)
  | group (value : String)
  deriving Repr, BEq

def Principal.text : Principal → String
  | .name n => n
  | .group n => "@" ++ n

structure Scope where
  inherit : Bool := true
  grants : List (Principal × Role) := []
  deriving Repr, BEq

structure PermFile where
  folder : Scope
  files : List (String × Scope) := []
  deriving Repr, BEq

/-- Parsed maps have unique keys. Directory iteration follows Rust's name order. -/
structure Acl where
  directory : List DirectoryEntry := []
  groups : List (String × List String) := []
  perms : List (Path × PermFile) := []
  deriving Repr, BEq

/-- Extensional leaf map. Directories exist only as prefixes of present leaves. -/
abbrev BlobHash := String
abbrev Tree := Path → Option BlobHash

def treeOf (entries : List (Path × BlobHash)) : Tree := fun p => entries.lookup p

inductive EntryKind where
  | file | dir
  deriving BEq, Repr

inductive Visibility where
  | full | traverse | hidden
  deriving Repr, BEq, DecidableEq

inductive BranchKind where
  | default | side
  deriving BEq, Repr, DecidableEq

inductive ChangeKind where
  | create | modify | delete
  deriving BEq, Repr

/-- The caller supplies the diff against the preceding tree. -/
structure CommitOp where
  path : Path
  kind : ChangeKind
  deriving Repr

end GitFacet
