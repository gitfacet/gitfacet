import GitFacet
import Lean.Data.Json

open GitFacet
open Lean (Json toJson fromJson?)
open Lean.Json (mkObj)

namespace Oracle

abbrev Result := Except String

def parseRole (j : Json) : Result Role := do
  match ← j.getStr? with
  | "none" => return .none
  | "read" => return .read
  | "write" => return .write
  | "admin" => return .admin
  | other => throw s!"unknown role {other}"

def roleName : Role → String
  | .none => "none"
  | .read => "read"
  | .write => "write"
  | .admin => "admin"

def entries (j : Json) (key : String) : Result (List (String × Json)) := do
  return (← (← j.getObjVal? key).getObj?).toList

def array (j : Json) (key : String) : Result (List Json) :=
  j.getObjValAs? (List Json) key

def parseScope (j : Json) : Result Scope := do
  let grants ← (← entries j "grants").mapM fun (name, value) => do
    let principal : Principal := if name.startsWith "@" then
      .group (name.drop 1).toString else .name name
    return (principal, ← parseRole value)
  return { inherit := ← j.getObjValAs? Bool "inherit", grants }

def parsePerm (j : Json) : Result PermFile := do
  let files ← (← entries j "files").mapM fun (name, rule) => do
    return (name, ← parseScope rule)
  return { folder := ← parseScope j, files }

def parseEntry (j : Json) : Result DirectoryEntry := do
  let kind ← match ← j.getObjValAs? String "kind" with
    | "service" => pure IdentityKind.service
    | "user" => pure IdentityKind.user
    | other => throw s!"unknown identity kind {other}"
  return { name := ← j.getObjValAs? String "name", kind,
           iss := ← fromJson? (j.getObjValD "iss"), sub := ← fromJson? (j.getObjValD "sub"),
           email := ← fromJson? (j.getObjValD "email") }

def parseAcl (j : Json) : Result Acl := do
  let directory ← (← array j "directory").mapM parseEntry
  let groups ← (← entries j "groups").mapM fun (name, members) => do
    return (name, ← fromJson? (α := List String) members)
  let perms ← (← entries j "perms").mapM fun (dir, perm) => do
    return (pathOf dir, ← parsePerm perm)
  return { directory, groups, perms }

def optionalAcl (j : Json) : Result (Option Acl) :=
  if j == .null then pure none else some <$> parseAcl j

def parsePath (j : Json) : Result Path := pathOf <$> j.getObjValAs? String "path"

def parseOp (j : Json) : Result CommitOp := do
  let kind ← match ← j.getObjValAs? String "kind" with
    | "modify" => pure ChangeKind.modify
    | "create" => pure ChangeKind.create
    | "delete" => pure ChangeKind.delete
    | other => throw s!"unknown change kind {other}"
  return { path := ← parsePath j, kind }

def parseCommit (j : Json) : Result PushCommit := do
  return { ops := ← (← array j "ops").mapM parseOp,
           candidate := ← optionalAcl (j.getObjValD "candidate") }

def evaluate (j : Json) : Result Json := do
  let user ← j.getObjValAs? String "user"
  match ← j.getObjValAs? String "op" with
  | "acl" =>
    let acl ← parseAcl (← j.getObjVal? "acl")
    let path ← parsePath j
    return mkObj [
      ("dir_role", toJson (roleName (resolveDir acl user path))),
      ("file_role", toJson (roleName (resolveFile acl user path))),
      ("is_repo_admin", toJson ((repoAdmins acl).contains user)),
      ("compiled_matches", toJson (matchesCompiled (compileAcl acl user) path))]
  | "periods" =>
    let states ← (← array j "states").mapM optionalAcl
    return mkObj [("period_start", toJson (periodStart states user (← parsePath j)))]
  | "projection" =>
    let acl ← parseAcl (← j.getObjVal? "acl")
    let leaves ← (← array j "tree").mapM fun leaf => do
      return (← parsePath leaf, ← leaf.getObjValAs? String "content")
    let projected := filterTree acl user (treeOf leaves)
    let visible := leaves.filterMap fun (path, _) =>
      (projected path).map fun content =>
        mkObj [("path", toJson (pathText path)), ("content", toJson content)]
    return mkObj [("projected", toJson visible)]
  | "push" =>
    let acl ← parseAcl (← j.getObjVal? "base_acl")
    let branch ← j.getObjValAs? String "branch"
    let main ← j.getObjValAs? String "default_branch"
    let commits ← (← array j "commits").mapM parseCommit
    let kind := if branch == main then BranchKind.default else BranchKind.side
    return mkObj [("accepted", toJson (checkPush kind acl user commits))]
  | other => throw s!"unknown operation {other}"

end Oracle

def main : IO Unit := do
  let input ← IO.getStdin
  let output ← IO.getStdout
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    let result := match (Json.parse line).bind Oracle.evaluate with
      | .ok value => value
      | .error message => mkObj [("error", toJson message)]
    output.putStrLn result.compress
    output.flush
