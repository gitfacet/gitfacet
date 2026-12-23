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

def enumeration (j : Json) (key : String) (values : List (String × α)) : Result α := do
  let name ← j.getObjValAs? String key
  match values.lookup name with
  | some value => return value
  | none => throw s!"unknown {key} {name}"

def optionalPath (j : Json) (key : String) : Result (Option Path) :=
  (·.map pathOf) <$> fromJson? (α := Option String) (j.getObjValD key)

def triggers : List (String × CiTrigger) :=
  [("push:main", .pushMain), ("push:branch", .pushBranch), ("pull_request", .pullRequest)]

def parseJob (j : Json) : Result CiJob := do
  let on ← (← j.getObjValAs? (List String) "on").mapM fun name =>
    match triggers.lookup name with
    | some value => pure value
    | none => throw s!"unknown trigger {name}"
  return { id := ← j.getObjValAs? String "id", on, paths := ← j.getObjValAs? (List String) "paths",
           agent := ← j.getObjValAs? String "as", secretsFrom := ← optionalPath j "secrets_from",
           run := ← j.getObjValAs? (List String) "run", timeout := ← j.getObjValAs? Nat "timeout_minutes" }

def parseRequest (j : Json) (job : CiJob) : Result DispatchRequest := do
  return { workflowDir := pathOf (← j.getObjValAs? String "workflow_dir"), job
           trigger := ← enumeration j "trigger" triggers, identity := ← j.getObjValAs? String "identity"
           commits := ← j.getObjValAs? (List String) "commits"
           provenance := ← j.getObjValAs? (List (String × String)) "provenance"
           truncated := ← j.getObjValAs? Bool "truncated", approved := ← j.getObjValAs? Bool "approved"
           usedMinutes := ← j.getObjValAs? Nat "used_minutes"
           minuteLimit := ← j.getObjValAs? Nat "minute_limit" }

def outcomeName : DispatchOutcome → String
  | .queued => "queued"
  | .skipped .unauthorized => "dispatch_unauthorized"
  | .skipped .missingProvenance => "missing_provenance"
  | .skipped .quota => "quota_exceeded"

def parseEvidence (j : Json) : Result CiEvidence := do
  let images ← (← entries j "images").mapM fun (at_, paths) => do
    return (at_, ← fromJson? (α := List String) paths)
  return { base := ← j.getObjValAs? String "base", head := ← j.getObjValAs? String "head",
           target := ← j.getObjValAs? String "target", images }

def parseEdits (j : Json) : Result (List FileEdit) := do
  (← fromJson? (α := List Json) j).mapM fun e => do
    return { old := ← optionalPath e "old", new := ← optionalPath e "new" }

def parsePolicy (j : Json) : Result MergePolicy := do
  return { enabled := ← j.getObjValAs? Bool "enabled"
           protectedPaths := (← j.getObjValAs? (List String) "protected_paths").map pathOf
           requireThirdPartyApproval := ← j.getObjValAs? Bool "require_third_party_approval"
           requireGreenCi := ← j.getObjValAs? Bool "require_green_ci"
           requiredApprovals := ← j.getObjValAs? Nat "required_approvals"
           requireResolvedThreads := ← j.getObjValAs? Bool "require_resolved_threads" }

def parsePull (j : Json) : Result PullState := do
  let reviews ← (← array j "reviews").mapM fun r => do
    return { author := ← r.getObjValAs? String "author", revision := ← r.getObjValAs? String "revision"
             opinion := ← enumeration r "opinion" [("approve", .approve),
               ("request_changes", .requestChanges), ("comment", .comment)] : PullReview }
  let checks ← (← array j "checks").mapM fun c => do
    let conclusion ← if c.getObjValD "conclusion" == .null then pure none else
      some <$> enumeration c "conclusion" [("success", CheckConclusion.success), ("skipped", .skipped),
        ("failure", .failure), ("cancelled", .cancelled)]
    return { conclusion, inputs := ← parseEvidence (← c.getObjVal? "inputs") : CheckRun }
  let threads ← (← array j "threads").mapM fun t => do
    return { inline := ← t.getObjValAs? Bool "inline", resolved := ← t.getObjValAs? Bool "resolved" : PullThread }
  return { opener := ← j.getObjValAs? String "opener", revision := ← j.getObjValAs? String "revision"
           evidence := ← parseEvidence (← j.getObjVal? "evidence"), diff := ← parseEdits (← j.getObjVal? "diff")
           history := ← (← array j "history").mapM parseEdits, reviews, checks, threads }

def verdictName : MergeVerdict → String
  | .allowed => "allowed"
  | .invalidPolicy => "invalid_policy"
  | .approvalRequired => "approval_required"
  | .ciRequired => "ci_required"
  | .threadsUnresolved => "threads_unresolved"

/-- Operations of the CI and merge policies. `none` leaves the operation to `evaluate`. -/
def evaluateCi (op : String) (j : Json) : Result (Option Json) := do
  match op with
  | "ci_dispatch" =>
    let main : CiMain := { acl := ← parseAcl (← j.getObjVal? "acl") }
    let request ← parseRequest j (← parseJob (← j.getObjVal? "job"))
    let scope := jobScope main request.workflowDir request.job
    let run := queueRun main request "job" .external { workspace := "w", pool := "p" } 0
    return some (mkObj [("outcome", toJson (outcomeName (dispatch main request))),
      ("scope", toJson ((scope.map pathText).mergeSort (· ≤ ·))),
      ("viewer_reads_log", toJson (canViewRun main (← j.getObjValAs? String "user") run))])
  | "ci_secret_dirs" =>
    let old ← (← array j "old").mapM parseJob
    let new ← (← array j "new").mapM parseJob
    let dirs := ((changedSecretDirs old new).map pathText).eraseDups
    return some (mkObj [("secret_dirs", toJson (dirs.mergeSort (· ≤ ·)))])
  | "merge_protection" =>
    let policy ← parsePolicy (← j.getObjVal? "policy")
    let pull ← parsePull j
    return some (mkObj [("verdict", toJson (verdictName (evaluateMerge policy pull))),
      ("verdict_v1", toJson (verdictName (evaluateV1 policy pull)))])
  | _ => return none

def evaluate (j : Json) : Result Json := do
  let op ← j.getObjValAs? String "op"
  if let some reply ← evaluateCi op j then return reply
  let user ← j.getObjValAs? String "user"
  match op with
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
