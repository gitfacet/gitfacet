import GitFacet
import Lean.Data.Json

namespace GitFacet

def spaces (n : Nat) : String := String.ofList (List.replicate n ' ')

def yamlRole : Role → String
  | .none => "none"
  | .read => "read"
  | .write => "write"
  | .admin => "admin"

def yamlPrincipal : Principal → String
  | .name n => n
  | .group n => "\"@" ++ n ++ "\""

def yamlBool (b : Bool) : String := if b then "true" else "false"

def yamlScope (indent : Nat) (s : Scope) : List String :=
  let pad := spaces indent
  let grantLines := if s.grants.isEmpty then
      [pad ++ "grants: {}"]
    else
      (pad ++ "grants:") :: s.grants.map (fun g => spaces (indent + 2) ++ yamlPrincipal g.1 ++ ": " ++ yamlRole g.2)
  (pad ++ "inherit: " ++ yamlBool s.inherit) :: grantLines

def yamlPerm (p : PermFile) : String :=
  let root := ["version: 2"] ++ yamlScope 0 p.folder
  let fileLines := if p.files.isEmpty then [] else
    ["files:"] ++ p.files.flatMap (fun f =>
      (spaces 2 ++ f.1 ++ ":") :: yamlScope 4 f.2)
  String.intercalate "\n" (root ++ fileLines) ++ "\n"

def yamlIdentity (e : DirectoryEntry) : List String :=
  let kind := match e.kind with | .user => "user" | .service => "service"
  let fields := ["    type: " ++ kind] ++
    (e.iss.map (fun x => "    iss: " ++ x)).toList ++
    (e.sub.map (fun x => "    sub: " ++ x)).toList ++
    (e.email.map (fun x => "    email: " ++ x)).toList ++
    (if e.kind == .service then ["    owner: alice"] else [])
  ("  " ++ e.name ++ ":") :: fields

def yamlIdentities (xs : List DirectoryEntry) : String :=
  let lines := ["version: 3"] ++
    (if xs.isEmpty then ["identities: {}"] else ["identities:"] ++ xs.flatMap yamlIdentity)
  String.intercalate "\n" lines ++ "\n"

def toYamlFiles (a : Acl) : List (String × String) :=
  let identities := (".org/identities.yaml", yamlIdentities a.directory)
  let groups := a.groups.map (fun g =>
    (".org/groups/" ++ g.1 ++ ".yaml",
      String.intercalate "\n"
        (["version: 1"] ++
          (if g.2.isEmpty then ["members: []"] else ["members:"] ++ g.2.map (fun m => "  - " ++ m))) ++ "\n"))
  let perms := a.perms.map (fun p =>
    (if p.1.isEmpty then ".permissions" else pathText p.1 ++ "/.permissions", yamlPerm p.2))
  identities :: groups ++ perms

open Lean (Json toJson)
open Lean.Json (mkObj)

/- Build YAML and expectations from the same typed inputs. Only the exporter
imports Lean's JSON library; the policy kernel does not parse serialized data. -/

def filesJson (a : Acl) := mkObj ((toYamlFiles a).map fun (p,t) => (p, toJson t))

def issuer := "https://idp.example.test"

def person (name : String) (pending := false) : DirectoryEntry :=
  { name, iss := some (if name == "alice" then issuer ++ "///" else issuer)
    sub := if pending then none else some ("user_" ++ name)
    email := some (name ++ "@example.test") }

def people := [person "alice", person "bob" true, person "carol", person "dave",
  { name := "agent-ci", kind := .service, iss := some issuer, sub := some "mch_ci_001" },
  { name := "agent-bot", kind := .service, iss := some issuer, sub := some "mch_bot_001" }]

abbrev Grants := List (String × Role)

def scope (gs : Grants) (inherit := true) : Scope :=
  { inherit, grants := gs.map fun (n,r) =>
      (if n.startsWith "@" then .group (n.drop 1).toString else .name n, r) }

def perm (dir : String) (gs : Grants) (inherit := true)
    (files : List (String × Scope) := []) : Path × PermFile :=
  (pathOf dir, { folder := scope gs inherit, files })

def claimJson (a : Acl) (id sub derived : String) (email : Option String := none)
    (machine := false) (slashes := "") : Json :=
  let c : Claimed := { issuer := some (issuer ++ slashes), subject := sub, email, derived, machine }
  let named := fun (s n : String) => mkObj [("status", toJson s), ("name", toJson n)]
  let result := match directoryResolve a c with
    | .bound e => named "bound" e.name
    | .pending e => named "pending" e.name
    | .nameTaken n => named "name_taken" n
    | .derived n => named "derived" n
    | .unlisted => mkObj [("status", toJson "unlisted")]
  mkObj [("id", toJson id), ("issuer", toJson c.issuer), ("subject", toJson sub),
    ("email", toJson email), ("derived", toJson derived), ("machine", toJson machine),
    ("expected", result)]

def kindText (k : EntryKind) := if k == .file then "file" else "dir"

def roleJson (a : Acl) (id user path : String) (k : EntryKind := .file) : Json :=
  mkObj [("id", toJson id), ("user", toJson user), ("path", toJson path),
    ("kind", toJson (kindText k)), ("expected_role", toJson (yamlRole (roleAt a user (pathOf path) k)))]

def visibilityJson (a : Acl) (id user path : String) (k : EntryKind) (files : List String) : Json :=
  -- At the request boundary an unlisted identity has no resolved login.
  let login := if a.directory.any (·.name == user) then user else ""
  let entries := files.map fun f => (pathOf f, EntryKind.file)
  let vis := match visibility a login entries (pathOf path) k with
    | .full => "full" | .traverse => "traverse" | .hidden => "hidden"
  mkObj [("id", toJson id), ("user", toJson user), ("path", toJson path),
    ("kind", toJson (kindText k)), ("entries", toJson (files.map fun f => [f, "file"])),
    ("expected_visibility", toJson vis)]

def policyJson (id : String) (a : Acl) (claims roles views : List Json) : Json :=
  mkObj [("id", toJson id), ("files", filesJson a), ("repo_admins", toJson (repoAdmins a)),
    ("directory_checks", toJson claims), ("role_checks", toJson roles), ("visibility_checks", toJson views)]

def policies : List Json :=
  let a1 : Acl := {
    directory := people
    groups := [("eng", ["alice", "bob"]), ("ops", ["agent-ci", "carol"])]
    perms := [perm "" [("@all", .read), ("alice", .admin), ("@ops", .write)],
      perm "secret" [] false (files := [("plan.md", scope [("alice", .admin)])]),
      perm "secret/open" [("bob", .read)] false] }
  let a2 : Acl := {
    directory := people
    groups := [("ops", ["agent-ci"]), ("eng", ["alice", "bob"])]
    perms := [perm "" [("@all", .admin), ("@ops", .write)],
      perm "team" [("@eng", .write), ("carol", .admin)]] }
  let a3 : Acl := {
    directory := people
    groups := []
    perms := [perm "" [("alice", .admin), ("bob", .read)],
      perm "docs" [("@all", .read)] (files := [("secret.md", scope [] false), ("public.md", scope [("bob", .write)])]),
      perm "docs/private" [("alice", .admin)] false (files := [("release.md", scope [("bob", .read)])])] }
  let a4 : Acl := {
    directory := people
    groups := [("eng", ["bob", "carol"])]
    perms := [perm "" [("alice", .admin), ("@eng", .read)],
      perm "archive" [("@eng", .read)]] }
  let a5 : Acl := {
    directory := people
    groups := [("eng", ["bob", "carol"]), ("ops", ["carol", "dave"])]
    perms := [perm "" [("alice", .admin), ("@eng", .read), ("@ops", .write)],
      perm "shared" [("@eng", .write), ("@ops", .admin)]] }
  [
    policyJson "nested_inherit_and_reopen" a1
      [claimJson a1 "s1_bound_trailing_slash" "user_alice" "alice" (some "alice@example.test") (slashes := "///"),
       claimJson a1 "s1_pending_email" "new_bob" "bob" (some "bob@example.test") (slashes := "/"),
       claimJson a1 "s1_machine_service" "mch_ci_001" "agent-ci" (machine := true)]
      [roleJson a1 "s1_alice_secret_file" "alice" "secret/plan.md",
       roleJson a1 "s1_bob_secret_dir" "bob" "secret" .dir,
       roleJson a1 "s1_bob_reopened_file" "bob" "secret/open/public.md",
       roleJson a1 "s1_agent_capped" "agent-ci" "public.md"]
      [visibilityJson a1 "s1_bob_secret_visibility" "bob" "secret" .dir ["README.md", "secret/plan.md", "secret/open/public.md"],
       visibilityJson a1 "s1_bob_open_visibility" "bob" "secret/open" .dir ["secret/open/public.md"]],
    policyJson "all_and_service_group_cap" a2
      [claimJson a2 "s2_human_alice_bound" "user_alice" "alice",
       claimJson a2 "s2_machine_agent_bot" "mch_bot_001" "agent-bot" (machine := true),
       claimJson a2 "s2_human_reject_service" "mch_ci_001" "alice"]
      [roleJson a2 "s2_alice_root_admin" "alice" "README.md",
       roleJson a2 "s2_agent_ci_root_capped" "agent-ci" "README.md",
       roleJson a2 "s2_bob_all_admin" "bob" "team/task.md",
       roleJson a2 "s2_carol_team_admin" "carol" "team/task.md"]
      [visibilityJson a2 "s2_agent_team_full" "agent-ci" "team" .dir ["team/task.md"],
       visibilityJson a2 "s2_unknown_root_hidden" "nobody" "README.md" .file ["README.md"]],
    policyJson "direct_file_overrides" a3
      [claimJson a3 "s3_alice_exact_bound" "user_alice" "alice",
       claimJson a3 "s3_bob_pending" "missing" "bob" (some "bob@example.test"),
       claimJson a3 "s3_unknown_unlisted" "missing" "ghost"]
      [roleJson a3 "s3_bob_docs_read" "bob" "docs/readme.md",
       roleJson a3 "s3_bob_public_widened" "bob" "docs/public.md",
       roleJson a3 "s3_bob_secret_closed" "bob" "docs/secret.md",
       roleJson a3 "s3_bob_private_release" "bob" "docs/private/release.md"]
      [visibilityJson a3 "s3_bob_docs_full" "bob" "docs" .dir ["docs/readme.md", "docs/secret.md"],
       visibilityJson a3 "s3_bob_secret_hidden" "bob" "docs/secret.md" .file ["docs/secret.md"]],
    policyJson "directory_resolution_edges" a4
      [claimJson a4 "s4_trailing_exact" "user_alice" "x" (slashes := "////"),
       claimJson a4 "s4_email_pending" "none" "bob" (some "bob@example.test"),
       claimJson a4 "s4_machine_user_rejected" "user_alice" "alice" (machine := true),
       claimJson a4 "s4_name_taken" "unknown" "alice"]
      [roleJson a4 "s4_bob_archive_read" "bob" "archive/log.md",
       roleJson a4 "s4_carol_archive_read" "carol" "archive/log.md",
       roleJson a4 "s4_dave_archive_none" "dave" "archive/log.md"]
      [visibilityJson a4 "s4_dave_archive_hidden" "dave" "archive" .dir ["archive/log.md"],
       visibilityJson a4 "s4_bob_archive_full" "bob" "archive" .dir ["archive/log.md"]],
    policyJson "multi_group_union_max" a5
      [claimJson a5 "s5_alice_bound" "user_alice" "alice",
       claimJson a5 "s5_carol_bound" "user_carol" "carol",
       claimJson a5 "s5_unknown_unlisted" "x" "unknown"]
      [roleJson a5 "s5_bob_eng_write" "bob" "shared/a.md",
       roleJson a5 "s5_carol_max_admin" "carol" "shared/a.md",
       roleJson a5 "s5_dave_ops_admin" "dave" "shared/a.md",
       roleJson a5 "s5_alice_root_admin" "alice" "shared/a.md"]
      [visibilityJson a5 "s5_bob_shared_full" "bob" "shared" .dir ["shared/a.md"],
       visibilityJson a5 "s5_unknown_shared_hidden" "unknown" "shared" .dir ["shared/a.md"]]]

def padded (width n : Nat) : String :=
  let s := toString n
  String.ofList (List.replicate (width - s.length) '0') ++ s

def historyJson (id : String) (states : History) (path := "docs/guide.md")
    (moves : List Move := []) : Json :=
  let p := pathOf path
  let retained := retainedMoves states "bob" moves
  let inputs := states.zipIdx.map fun (a,i) =>
    mkObj [("commit", toJson (padded 40 (i+1))), ("files", toJson (a.map filesJson))]
  let changes := moves.map fun m =>
    mkObj [("src", toJson (pathText m.src)), ("dst", toJson (pathText m.dst)),
      ("state", toJson m.state), ("rank", toJson m.rank)]
  let probes := (List.range states.length).map fun i =>
    mkObj [("state", toJson i), ("rank", toJson 0),
      ("visible", toJson (visibleAt states "bob" p retained i 0))]
  mkObj [("id", toJson id), ("user", toJson "bob"), ("path", toJson path),
    ("states", toJson inputs), ("moves", toJson changes),
    ("expected_period_start", toJson (periodStart states "bob" p)),
    ("expected_visible_at", toJson probes)]

def histories : List Json :=
  let root := perm "" [("alice", .admin)]
  let read := perm "" [("alice", .admin), ("bob", .read)]
  let state := fun ps => some ({ directory := people.take 2, perms := ps } : Acl)
  let yes := state [read]
  let no := state [root]
  let secret := state [read, perm "secret" [] false]
  let folder := state [root, perm "projects" [("bob", .read)]]
  let revoked := state [read, perm "docs" [] true [("guide.md", scope [] false)]]
  let move := fun dst => [({ state := 1, rank := 0, src := pathOf "docs/old.md", dst := pathOf dst } : Move)]
  [historyJson "full_history_access" [yes, yes],
   historyJson "mid_history_grant_cut" [no, yes, yes],
   historyJson "revocation_erases_all" [yes, no],
   historyJson "grant_revoke_regrant" [no, yes, no, yes],
   historyJson "bridged_invalid_intermediate" [yes, none, yes],
   historyJson "unbridged_invalid_intermediate" [yes, none, no],
   historyJson "invalid_head_null" [yes, none],
   historyJson "rename_into_hidden_masks_source" [yes, secret] "docs/old.md" (move "secret/old.md"),
   historyJson "rename_between_readable_folders" [yes, yes] "docs/new.md" (move "docs/new.md"),
   historyJson "folder_grant_starts_period" [no, no, folder] "projects/a.md",
   historyJson "multiple_invalid_states_bridge" [yes, none, none, yes],
   historyJson "file_revoke_then_new_grant" [yes, revoked, yes]]

abbrev Leaves := List (String × String)

def asTree (xs : Leaves) := treeOf (xs.map fun (p,b) => (pathOf p,b))

def treeJson (paths : List String) (tree : Tree) :=
  mkObj (paths.filterMap fun p => (tree (pathOf p)).map fun b => (p,toJson b))

def projectionJson (i : Nat) : Json :=
  let n := toString i
  let inDocs := i % 2 == 0
  let item := (if inDocs then "docs" else "hidden") ++ "/item" ++ n ++ ".md"
  let a : Acl := {
    directory := [person "alice", person "bob"]
    perms := [perm "" [("bob", .read)], perm "hidden" [] false] ++
      (if i > 5 then [perm "docs" [("bob", .write)]] else []) }
  let up := [(item,"up-" ++ n), ("public.md","public-" ++ n), ("hidden/removed.md","removed-" ++ n)]
  let alt := [(item,(if inDocs then "up-" else "mutated-hidden-") ++ n),
    ("public.md","public-" ++ n), ("hidden/added.md","added-" ++ n)]
  let client := [(item,"client-" ++ n), ("public.md","client-public-" ++ n),
    ("hidden/removed.md","client-hidden-" ++ n)]
  let paths := ((up ++ alt ++ client).map Prod.fst).eraseDups
  mkObj [("id", toJson ("projection_noninterference_" ++ padded 2 i)),
    ("user", toJson "bob"), ("files", filesJson a),
    ("upstream_tree", treeJson paths (asTree up)), ("upstream_tree_alt", treeJson paths (asTree alt)),
    ("client_tree", treeJson paths (asTree client)),
    ("expected_filtered", treeJson paths (filterTree a "bob" (asTree up))),
    ("expected_replayed", treeJson paths (replaySplice a "bob" (asTree up) (asTree client)))]

/-- These fixtures use one operation per commit. Metadata edits serialize the
very same candidate ACL supplied to the sequential policy. -/
structure Edit where
  path : String
  content : String
  kind : ChangeKind := .modify
  candidate : Option Acl := none

def metadata (path : String) (next : Acl) : Edit :=
  { path, candidate := some next, content := ((toYamlFiles next).lookup path).get! }

def pushJson (id : String) (a : Acl) (user : String) (edits : List Edit)
    (branch : BranchKind := .default) : Json :=
  let commits : List PushCommit := edits.map fun e =>
    { ops := [⟨pathOf e.path, e.kind⟩], candidate := e.candidate }
  let inputs := edits.map fun e =>
    let k := match e.kind with | .create => "create" | .modify => "modify" | .delete => "delete"
    let op := mkObj [("path", toJson e.path), ("kind", toJson k), ("content", toJson e.content)]
    mkObj [("ops", toJson [op])]
  mkObj [("id", toJson id), ("user", toJson user), ("base_files", filesJson a),
    ("branch", toJson (if branch == .default then "default" else "side")),
    ("commits", toJson inputs), ("expected_accepted", toJson (checkPush branch a user commits))]

def pushes : List Json :=
  let root := perm "" [("alice", .admin), ("bob", .write)]
  let docs := perm "docs" [("bob", .write), ("carol", .admin)]
  let ro := perm "readonly" [("bob", .read)] false
  let secret := perm "secret" [("alice", .admin)] false
  let base : Acl := {
    directory := [person "alice", person "bob", person "carol"]
    perms := [root, docs, ro, secret] }
  let fileGrant := perm "readonly" [("bob", .read)] false [("new.md", scope [("bob", .write)])]
  let confined := { base with perms := [root, docs, fileGrant, secret] }
  let editDocs := fun gs => metadata "docs/.permissions" { base with perms := [root, perm "docs" gs, ro, secret] }
  let group := { base with groups := [("eng", ["alice"])] }
  let groupEdit := metadata ".org/groups/eng.yaml" { base with groups := [("eng", ["bob"])] }
  let guide := fun text => ({ path := "docs/guide.md", content := text } : Edit)
  let restricted := { base with perms := [perm "" [("alice", .admin)], perm "docs" [("carol", .admin)], ro, secret] }
  [pushJson "authorized_modify" base "bob" [guide "updated"],
   pushJson "authorized_create_parent_write" base "bob" [⟨"docs/new.md", "new", .create, none⟩],
   pushJson "unauthorized_create_parent_read_only" confined "bob" [⟨"readonly/new.md", "new", .create, none⟩],
   pushJson "unauthorized_hidden_modify" base "bob" [{ path := "secret/hidden.md", content := "leak" }],
   pushJson "folder_admin_nested_permissions" base "carol" [editDocs [("bob", .write)]],
   pushJson "non_admin_permissions_edit" base "bob" [editDocs [("bob", .admin)]],
   pushJson "repo_admin_org_group_edit" group "alice" [groupEdit],
   pushJson "folder_only_admin_org_edit" group "carol" [groupEdit],
   pushJson "multi_commit_self_elevation" restricted "bob"
     [metadata "docs/.permissions" { restricted with perms := [perm "" [("alice", .admin)],
       perm "docs" [("bob", .write)], ro, secret] }, guide "second"],
   pushJson "side_authorized_ordinary_write" base "bob" [guide "side update"] .side,
   pushJson "side_admin_permissions_refused" base "alice" [editDocs [("alice", .admin)]] .side,
   pushJson "side_repo_admin_org_refused" base "alice"
     [metadata ".org/identities.yaml" { base with directory := [] }] .side,
   pushJson "root_permissions_remove_human_admins" base "alice"
     [metadata ".permissions" { base with perms := [perm "" [], docs, ro, secret] }]]

def writeVector (root : System.FilePath) (name : String) (cases : List Json) : IO Unit := do
  let data := mkObj [("schema_version", toJson 1), ("scenarios", toJson cases)]
  IO.FS.writeFile (root / (name ++ "_conformance.json")) (data.pretty ++ "\n")

end GitFacet

def main (args : List String) : IO Unit := do
  let root := System.FilePath.mk (args.headD "../vectors")
  IO.FS.createDirAll root
  GitFacet.writeVector root "acl" GitFacet.policies
  GitFacet.writeVector root "periods" GitFacet.histories
  GitFacet.writeVector root "projection" ((List.range 10).map fun i => GitFacet.projectionJson (i+1))
  GitFacet.writeVector root "push" GitFacet.pushes
