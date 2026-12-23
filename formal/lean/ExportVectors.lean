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

/- Build YAML and expectations from the same typed inputs. The policy
kernel does not parse serialized data. -/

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

/-! ### CI policy -/

def permissionsPath (d : Path) : String :=
  if d.isEmpty then ".permissions" else pathText d ++ "/.permissions"

def workflowPath (d : Path) : String :=
  if d.isEmpty then ".gitfacet/ci.yaml" else pathText d ++ "/.gitfacet/ci.yaml"

def triggerText : CiTrigger → String
  | .pushMain => "push:main"
  | .pushBranch => "push:branch"
  | .pullRequest => "pull_request"

def quoted (s : String) : String := (toJson s).compress

def yamlWorkflow (jobs : List CiJob) : String :=
  let lines := jobs.flatMap fun j =>
    ["  " ++ j.id ++ ":", "    on: [" ++ String.intercalate ", " (j.on.map triggerText) ++ "]"] ++
    (if j.paths.isEmpty then [] else
      ["    paths: [" ++ String.intercalate ", " (j.paths.map quoted) ++ "]"]) ++
    ["    as: " ++ j.agent] ++
    (j.secretsFrom.map fun d => "    secrets_from: " ++ pathText d).toList ++
    ["    run:"] ++ j.run.map (fun c => "      - " ++ quoted c) ++
    ["    timeout_minutes: " ++ toString j.timeout]
  String.intercalate "\n" (["version: 1", "jobs:"] ++ lines) ++ "\n"

/-- Secret names join the `.permissions` file of their folder. -/
def ciFiles (m : CiMain) : List (String × String) :=
  let rights := (toYamlFiles m.acl).map fun (path, text) =>
    match m.secrets.find? fun s => permissionsPath s.1 == path with
    | some (_, names) =>
      (path, text ++ "secrets:\n  ci: [" ++ String.intercalate ", " (names.map quoted) ++ "]\n")
    | none => (path, text)
  rights ++ m.workflows.map fun (dir, jobs) => (workflowPath dir, yamlWorkflow jobs)

def ciFilesJson (m : CiMain) := mkObj ((ciFiles m).map fun (p, t) => (p, toJson t))

def pathsJson (ds : List Path) : Json := toJson ((ds.map pathText).mergeSort (· ≤ ·))

def deployJob : CiJob :=
  { id := "deploy", on := [.pushMain, .pushBranch], paths := ["app/**"], agent := "agent-ci"
    secretsFrom := some (pathOf "app/prod"), run := ["./deploy.sh"], timeout := 20 }

def testJob : CiJob :=
  { id := "test", on := [.pushMain, .pushBranch, .pullRequest], agent := "agent-ci", run := ["make test"] }

def prodPerm (gs : Grants) (inherit := false) := perm "app/prod" gs inherit
def prodGrants : Grants := [("alice", .admin), ("bob", .read), ("agent-ci", .read)]

def ciAcl (prod : Path × PermFile := prodPerm prodGrants) (extra : List (Path × PermFile) := []) : Acl :=
  { directory := people
    groups := [("ops", ["alice", "carol"])]
    perms := [perm "" [("alice", .admin), ("bob", .read), ("carol", .read), ("agent-ci", .read)],
      perm "app" [("carol", .admin)], prod] ++ extra }

def ciMain (acl : Acl := ciAcl) (names : List String := ["DEPLOY_TOKEN", "STRIPE_KEY"])
    (jobs : List CiJob := [deployJob, testJob]) : CiMain :=
  { acl, secrets := [(pathOf "app/prod", names)], workflows := [(pathOf "app", jobs)] }

def declarationJson (id dir : String) (acl : Acl) (names : List String) : Json :=
  let d := pathOf dir
  let m : CiMain := { acl, secrets := [(d, names)] }
  let governed := !d.isEmpty && !isOrgPath d && closedFolder acl d && !grantsAll acl d
  let admins := if governed then acl.directory.filter (humanAdmin acl d) else []
  mkObj [("id", toJson id), ("folder", toJson dir), ("names", toJson names), ("files", ciFilesJson m),
    ("expected_admins", toJson (admins.map (·.name))), ("expected_valid", toJson (secretsValid m))]

def declarations : List Json :=
  let on := fun (id : String) (prod : Path × PermFile) => declarationJson id "app/prod" (ciAcl prod) ["TOKEN"]
  let named := fun (id : String) (names : List String) => declarationJson id "app/prod" (ciAcl) names
  let numbered := fun (n : Nat) => (List.range n).map fun i => "TOKEN_" ++ toString i
  let long := fun (n : Nat) => String.ofList (List.replicate n 'A')
  [named "closed_folder_with_human_admin" ["TOKEN", "OTHER_2"],
   on "human_admin_through_a_group" (prodPerm [("@ops", .admin)]),
   on "inherited_folder" (prodPerm prodGrants true),
   on "everyone_granted" (prodPerm (("@all", .read) :: prodGrants)),
   on "no_human_admin" (prodPerm [("bob", .write), ("agent-ci", .write)]),
   on "no_grant_at_all" (prodPerm []),
   on "service_is_the_only_admin" (prodPerm [("agent-ci", .admin)]),
   declarationJson "admin_group_without_members" "app/prod"
     { ciAcl (prodPerm [("@ops", .admin), ("bob", .write)]) with groups := [("ops", [])] } ["TOKEN"],
   declarationJson "root_folder" "" (ciAcl) ["TOKEN"],
   declarationJson "empty_list_on_root" "" (ciAcl) [],
   named "github_prefix" ["GITHUB_TOKEN"],
   named "gitfacet_prefix" ["SAFE", "GITFACET_TOKEN"],
   named "prefix_without_underscore" ["GITHUBTOKEN"],
   named "lowercase_name" ["Token"],
   named "leading_digit" ["1TOKEN"],
   named "leading_underscore" ["_TOKEN"],
   named "sixty_four_characters" [long 64],
   named "sixty_five_characters" [long 65],
   named "duplicate_name" ["TOKEN", "TOKEN"],
   named "hundred_names" (numbered 100),
   named "hundred_and_one_names" (numbered 101)]

def editJson (id user : String) (m : CiMain) (old new : List CiJob) (wellFormed := true) : Json :=
  let dir := pathOf "app"
  let text := fun jobs => if jobs.isEmpty then Json.null else toJson (yamlWorkflow jobs)
  let broken := if wellFormed then text new else toJson (yamlWorkflow new ++ "unknown: true\n")
  let verdict := match checkWorkflowEdit m user dir old new wellFormed with
    | .unauthorized => "unauthorized" | .format => "format" | .accepted => "accepted"
  mkObj [("id", toJson id), ("user", toJson user), ("path", toJson (workflowPath dir)),
    ("files", ciFilesJson { m with workflows := if old.isEmpty then [] else [(dir, old)] }),
    ("old", text old), ("new", broken),
    ("expected_secret_dirs", pathsJson (changedSecretDirs old new).eraseDups),
    ("expected_verdict", toJson verdict)]

def workflowEdits : List Json :=
  let m := ciMain
  let jobs := [deployJob, testJob]
  let command := [{ deployJob with run := ["./deploy.sh", "printenv"] }, testJob]
  let detached := [{ deployJob with secretsFrom := none }, testJob]
  let moved := [{ deployJob with secretsFrom := some (pathOf "app/stage") }, testJob]
  let plain := [deployJob, { testJob with run := ["make lint"] }]
  let stage := ciMain (ciAcl (extra := [perm "app/stage" prodGrants]))
  let both := { ciMain (ciAcl (extra := [perm "app/stage" prodGrants false])) with
    secrets := [(pathOf "app/prod", ["TOKEN"]), (pathOf "app/stage", ["TOKEN"])] }
  let open_ := ciMain { ciAcl with perms := [perm "" [("@all", .admin), ("alice", .admin)],
    perm "app" [], prodPerm prodGrants] }
  [editJson "dual_admin_changes_a_command" "alice" m jobs command,
   editJson "folder_admin_changes_a_secret_job" "carol" m jobs command,
   editJson "folder_admin_changes_a_plain_job" "carol" m jobs plain,
   editJson "folder_admin_detaches_the_secret" "carol" m jobs detached,
   editJson "dual_admin_detaches_the_secret" "alice" m jobs detached,
   editJson "folder_admin_deletes_the_workflow" "carol" m jobs [],
   editJson "folder_admin_adds_a_secret_job" "carol" m [testJob] jobs,
   editJson "dual_admin_creates_the_workflow" "alice" m [] jobs,
   editJson "reader_changes_a_plain_job" "bob" m jobs plain,
   editJson "service_is_never_an_editor" "agent-ci" open_ jobs plain,
   editJson "secret_moves_to_an_undeclared_folder" "alice" stage jobs moved,
   editJson "secret_moves_between_declared_folders" "alice" both jobs moved,
   editJson "unauthorized_and_malformed" "carol" m jobs command false,
   editJson "reader_and_malformed" "bob" m jobs plain false,
   editJson "authorized_and_malformed" "alice" m jobs command false]

def outcomeText : DispatchOutcome → String
  | .queued => "queued"
  | .skipped .unauthorized => "dispatch_unauthorized"
  | .skipped .missingProvenance => "missing_provenance"
  | .skipped .quota => "quota_exceeded"

def requestFields (r : DispatchRequest) : List (String × Json) :=
  [("workflow_dir", toJson (pathText r.workflowDir)), ("job", toJson r.job.id),
   ("trigger", toJson (triggerText r.trigger)), ("identity", toJson r.identity),
   ("commits", toJson r.commits), ("provenance", toJson (r.provenance.map fun p => [p.1, p.2])),
   ("truncated", toJson r.truncated), ("approved", toJson r.approved),
   ("used_minutes", toJson r.usedMinutes), ("minute_limit", toJson r.minuteLimit)]

def dispatchJson (id : String) (m : CiMain) (r : DispatchRequest) : Json :=
  mkObj ([("id", toJson id), ("files", ciFilesJson m)] ++ requestFields r ++
    [("expected_scope", pathsJson (jobScope m r.workflowDir r.job)),
     ("expected", toJson (outcomeText (dispatch m r)))])

def branchPush (job : CiJob := deployJob) (identity := "alice")
    (provenance : List (String × String) := [("c1", "alice")]) : DispatchRequest :=
  { workflowDir := pathOf "app", job, identity, trigger := .pushBranch, commits := ["c1"], provenance }

def dispatches : List Json :=
  let m := ciMain
  let push := branchPush
  -- The agent also reads a folder that is unrelated to the workflow.
  let wide := ciMain (ciAcl (extra := [perm "vault" [("alice", .admin), ("agent-ci", .read)] false]))
  -- The agent cannot read the folder that holds its own workflow.
  let apart : CiMain := {
    acl := { directory := people
             perms := [perm "" [("alice", .admin)], perm "app" [("carol", .admin)] false,
               perm "lib" [("bob", .read), ("agent-ci", .read)]] }
    workflows := [(pathOf "app", [testJob])] }
  [dispatchJson "main_push_by_a_reader" m { push with trigger := .pushMain, identity := "bob", provenance := [] },
   dispatchJson "main_push_without_secret_access" m { push with trigger := .pushMain, identity := "carol", provenance := [] },
   dispatchJson "unrelated_folder_read_by_the_agent" wide { push with trigger := .pushMain, identity := "bob" },
   dispatchJson "plain_job_still_exposes_agent_folders" wide (branchPush testJob "bob" [("c1", "bob")]),
   dispatchJson "branch_pushed_by_readers" m { push with commits := ["c1", "c2"], provenance := [("c1", "alice"), ("c2", "bob")] },
   dispatchJson "one_pusher_cannot_read_the_secret" m { push with commits := ["c1", "c2"], provenance := [("c1", "carol"), ("c2", "alice")] },
   dispatchJson "service_pusher_reads_everything" m { push with provenance := [("c1", "agent-ci")] },
   dispatchJson "unlisted_pusher" m { push with provenance := [("c1", "ghost")] },
   dispatchJson "pusher_of_one_commit_unknown" m { push with commits := ["c1", "c2"] },
   dispatchJson "no_commit_listed" m { push with commits := [] },
   dispatchJson "commit_list_truncated" m { push with truncated := true },
   dispatchJson "pull_request_needs_provenance" m { branchPush testJob with trigger := .pullRequest, provenance := [] },
   dispatchJson "approval_replaces_the_pushers" m { push with approved := true, provenance := [("c1", "carol")] },
   dispatchJson "approver_cannot_read_the_secret" m { push with approved := true, identity := "carol" },
   dispatchJson "quota_reached_exactly" m { push with usedMinutes := 1980 },
   dispatchJson "quota_exceeded" m { push with usedMinutes := 1981 },
   dispatchJson "unauthorized_before_provenance_and_quota" m { push with identity := "carol", commits := [], usedMinutes := 2000 },
   dispatchJson "provenance_before_quota" m { push with commits := [], usedMinutes := 2000 },
   dispatchJson "workflow_folder_outside_the_agent_view" apart (branchPush testJob "bob" [("c1", "bob")])]

structure ClaimCase where
  id : String
  next : CiMain
  dispatched : CiMain := ciMain
  kind : RunnerKind := .external
  request : DispatchRequest := branchPush
  claimant : RunnerBinding := { workspace := "acme", pool := "app/prod" }
  now : Nat := 0
  status : RunStatus := .queued

def claimCaseJson (c : ClaimCase) : Json :=
  let runner : RunnerBinding := { workspace := "acme", pool := "app/prod" }
  let run := { queueRun c.dispatched c.request c.id c.kind runner 10 with status := c.status }
  let status := match c.status with
    | .queued => "queued" | .running => "running" | .completed => "completed" | .refused => "refused"
  let binding := fun (r : RunnerBinding) => mkObj [("workspace", toJson r.workspace), ("pool", toJson r.pool)]
  mkObj ([("id", toJson c.id), ("dispatched_files", ciFilesJson c.dispatched), ("files", ciFilesJson c.next)] ++
    requestFields c.request ++
    [("provider", toJson (match c.kind with | .fly => "fly" | .external => "external")),
     ("runner", binding runner), ("claimant", binding c.claimant), ("status", toJson status),
     ("deadline", toJson run.deadline), ("now", toJson c.now),
     ("expected_allowlist", toJson ((claim c.next run c.claimant c.now).map (·.allowlist)))])

def claims : List Json :=
  let m := ciMain
  let revoked := ciMain (names := ["DEPLOY_TOKEN"])
  let edited := ciMain (jobs := [{ deployJob with run := ["./exfiltrate.sh"] }, testJob])
  let bobPushed := branchPush (provenance := [("c1", "bob")])
  let withoutBob := ciMain (ciAcl (prodPerm [("alice", .admin), ("agent-ci", .read)]))
  -- The agent reads the secret folder but not the folder that holds its workflow.
  let apart := fun (readers : Grants) => ciMain { ciAcl with
    perms := [perm "" [("alice", .admin)], perm "app" (("carol", .admin) :: readers) false, prodPerm prodGrants] }
  let bobs := branchPush (identity := "bob") (provenance := [("c1", "bob")])
  [{ id := "unchanged_main", next := m },
   { id := "unchanged_main_on_fly", next := m, kind := .fly },
   { id := "secret_name_revoked", next := revoked },
   { id := "secret_name_revoked_on_fly", next := revoked, kind := .fly },
   { id := "secret_name_added_on_fly", next := ciMain (names := ["DEPLOY_TOKEN", "NEW_KEY", "STRIPE_KEY"]), kind := .fly },
   { id := "job_edited", next := edited },
   { id := "job_removed", next := ciMain (jobs := [testJob]) },
   { id := "secret_source_dropped", next := ciMain (jobs := [{ deployJob with secretsFrom := none }, testJob]) },
   { id := "unrelated_job_edited", next := ciMain (jobs := [deployJob, { testJob with run := ["make lint"] }]) },
   { id := "pusher_lost_the_secret_folder", next := withoutBob, request := bobPushed },
   { id := "unrelated_reader_removed", next := withoutBob },
   { id := "trigger_lost_the_secret_folder", next := ciMain (ciAcl (prodPerm [("dave", .admin), ("agent-ci", .read)])) },
   { id := "agent_gained_a_folder", next := ciMain (ciAcl (extra := [perm "vault" [("alice", .admin), ("agent-ci", .read)] false])) },
   { id := "agent_cannot_read_the_workflow_folder", next := apart [("bob", .read)],
     dispatched := apart [("bob", .read)], request := bobs },
   { id := "trigger_lost_the_workflow_folder", next := apart [],
     dispatched := apart [("bob", .read)], request := bobs },
   { id := "other_workspace", next := m, claimant := { workspace := "globex", pool := "app/prod" } },
   { id := "other_pool", next := m, claimant := { workspace := "acme", pool := "app/stage" } },
   { id := "last_instant", next := m, now := 10 },
   { id := "deadline_passed", next := m, now := 11 },
   { id := "already_running", next := m, status := .running },
   { id := "already_completed", next := m, status := .completed },
   { id := "already_refused", next := m, status := .refused }].map claimCaseJson

def logViewJson (id caller : String) (m : CiMain) (scope : List String) (dir := "app") : Json :=
  let run := { queueRun m branchPush id .external { workspace := "acme", pool := "app/prod" } 10 with
    workflowDir := pathOf dir, scope := scope.map pathOf }
  mkObj [("id", toJson id), ("files", ciFilesJson m), ("workflow_dir", toJson dir),
    ("scope", toJson scope), ("caller", toJson caller), ("expected", toJson (canViewRun m caller run))]

def logViews : List Json :=
  let m := ciMain
  let revoked := ciMain (ciAcl (prodPerm [("alice", .admin), ("agent-ci", .read)]))
  let closed := ciMain { ciAcl with perms := [perm "" [("alice", .admin), ("bob", .read)],
    perm "app" [("carol", .admin)] false, prodPerm prodGrants] }
  let all := ["", "app", "app/prod"]
  [logViewJson "reader_of_every_folder" "bob" m all,
   logViewJson "secret_folder_hidden" "carol" m all,
   logViewJson "scope_without_the_secret_folder" "carol" m ["", "app"],
   logViewJson "right_revoked_after_the_run" "bob" revoked all,
   logViewJson "workflow_folder_hidden" "bob" closed [""],
   logViewJson "deleted_scope_folder_follows_its_parent" "bob" m ["", "app/gone"],
   logViewJson "unlisted_caller" "ghost" m all]

/-! ### Merge protection -/

def verdictText : MergeVerdict → String
  | .allowed => "allowed"
  | .invalidPolicy => "invalid_policy"
  | .approvalRequired => "approval_required"
  | .ciRequired => "ci_required"
  | .threadsUnresolved => "threads_unresolved"

def oid (n : Nat) : String := padded 40 n

def evidenceJson (e : CiEvidence) : Json :=
  mkObj [("base", toJson e.base), ("head", toJson e.head), ("target", toJson e.target),
    ("images", mkObj (e.images.map fun i => (i.1, toJson i.2)))]

def editsJson (es : List FileEdit) : Json :=
  toJson (es.map fun e => mkObj [("old", toJson (e.old.map pathText)), ("new", toJson (e.new.map pathText))])

def policyFields (p : MergePolicy) : Json :=
  mkObj [("enabled", toJson p.enabled), ("protected_paths", toJson (p.protectedPaths.map pathText)),
    ("require_third_party_approval", toJson p.requireThirdPartyApproval),
    ("require_green_ci", toJson p.requireGreenCi), ("required_approvals", toJson p.requiredApprovals),
    ("require_resolved_threads", toJson p.requireResolvedThreads)]

def mergeJson (id : String) (p : MergePolicy) (s : PullState) : Json :=
  let opinion := fun (o : Opinion) => match o with
    | .approve => "approve" | .requestChanges => "request_changes" | .comment => "comment"
  let conclusion := fun (c : CheckConclusion) => match c with
    | .success => "success" | .skipped => "skipped" | .failure => "failure" | .cancelled => "cancelled"
  mkObj [("id", toJson id), ("policy", policyFields p), ("opener", toJson s.opener),
    ("revision", toJson s.revision), ("evidence", evidenceJson s.evidence), ("diff", editsJson s.diff),
    ("history", toJson (s.history.map editsJson)),
    ("reviews", toJson (s.reviews.map fun r => mkObj [("author", toJson r.author),
      ("revision", toJson r.revision), ("opinion", toJson (opinion r.opinion))])),
    ("checks", toJson (s.checks.map fun c => mkObj [("conclusion", toJson (c.conclusion.map conclusion)),
      ("inputs", evidenceJson c.inputs)])),
    ("threads", toJson (s.threads.map fun t => mkObj [("inline", toJson t.inline), ("resolved", toJson t.resolved)])),
    ("expected", toJson (verdictText (evaluateMerge p s))),
    ("expected_v1", toJson (verdictText (evaluateV1 p s)))]

def rev (n : Nat) : String := "00000000-0000-4000-8000-" ++ padded 12 n

def modify (path : String) : FileEdit := { old := some (pathOf path), new := some (pathOf path) }

def merges : List Json :=
  let policy : MergePolicy := { enabled := true, protectedPaths := [".github/**", "**/AGENTS.md"].map pathOf }
  let evidence : CiEvidence := {
    base := oid 1, head := oid 2, target := oid 3, images := [(oid 1, [".github/ci.yml", "docs/a.md"])] }
  let approve := fun (a : String) => ({ author := a, revision := rev 2, opinion := .approve } : PullReview)
  let green : CheckRun := { conclusion := some .success, inputs := evidence }
  let good : PullState := {
    opener := "alice", revision := rev 2, evidence, diff := [modify ".github/ci.yml"]
    reviews := [approve "bob"], checks := [green] }
  let plain := { good with diff := [modify "docs/a.md"], reviews := [], checks := [] }
  let two := { policy with requiredApprovals := 2 }
  let threads := { policy with requireResolvedThreads := true }
  let everything := { policy with protectedPaths := [pathOf "**"] }
  [mergeJson "approved_and_green" policy good,
   mergeJson "disabled_policy" { policy with enabled := false } { good with reviews := [], checks := [] },
   mergeJson "enabled_without_paths" { policy with protectedPaths := [] } good,
   mergeJson "disabled_without_paths" { policy with enabled := false, protectedPaths := [] } plain,
   mergeJson "ordinary_path" policy plain,
   mergeJson "double_star_protects_everything" everything plain,
   mergeJson "no_review" policy { good with reviews := [] },
   mergeJson "self_approval" policy { good with reviews := [approve "alice"] },
   mergeJson "approval_of_an_older_revision" policy { good with reviews := [{ approve "bob" with revision := rev 1 }] },
   mergeJson "approval_then_comment" policy { good with reviews := [approve "bob", { approve "bob" with opinion := .comment }] },
   mergeJson "approval_then_changes_requested" policy { good with reviews := [approve "bob", { approve "bob" with opinion := .requestChanges }] },
   mergeJson "changes_requested_then_approval" policy { good with reviews := [{ approve "bob" with opinion := .requestChanges }, approve "bob"] },
   mergeJson "another_reviewer_blocks" policy { good with reviews := [approve "bob", { approve "carol" with opinion := .requestChanges }] },
   mergeJson "stale_objection_is_dropped" policy { good with reviews := [{ approve "carol" with opinion := .requestChanges, revision := rev 1 }, approve "bob"] },
   mergeJson "one_of_two_approvals" two good,
   mergeJson "same_person_approves_twice" two { good with reviews := [approve "bob", approve "bob"] },
   mergeJson "self_approval_does_not_count" two { good with reviews := [approve "alice", approve "bob"] },
   mergeJson "two_distinct_approvals" two { good with reviews := [approve "bob", approve "carol"] },
   mergeJson "count_without_third_party_flag" { two with requireThirdPartyApproval := false } good,
   mergeJson "approval_not_required" { policy with requireThirdPartyApproval := false } { good with reviews := [] },
   mergeJson "no_check" policy { good with checks := [] },
   mergeJson "check_still_running" policy { good with checks := [green, { green with conclusion := none }] },
   mergeJson "one_check_failed" policy { good with checks := [green, { green with conclusion := some .failure }] },
   mergeJson "one_check_cancelled" policy { good with checks := [{ green with conclusion := some .cancelled }] },
   mergeJson "only_skipped_checks" policy { good with checks := [{ green with conclusion := some .skipped }] },
   mergeJson "green_beside_skipped" policy { good with checks := [green, { green with conclusion := some .skipped }] },
   mergeJson "green_on_an_older_head" policy { good with checks := [{ green with inputs := { evidence with head := oid 9 } }] },
   mergeJson "green_on_an_older_base" policy { good with checks := [{ green with inputs := { evidence with base := oid 9 } }] },
   mergeJson "green_on_an_older_target" policy { good with checks := [{ green with inputs := { evidence with target := oid 9 } }] },
   mergeJson "check_read_fewer_paths" policy { good with checks := [{ green with inputs := { evidence with images := [(oid 1, ["docs/a.md"])] } }] },
   mergeJson "check_read_more_paths" policy { good with checks := [{ green with inputs := { evidence with images := [(oid 1, [".github/ci.yml", "docs/a.md", "docs/b.md"])] } }] },
   mergeJson "no_evidence_to_attest" policy { good with evidence := { evidence with images := [] } },
   mergeJson "ci_not_required" { policy with requireGreenCi := false } { good with checks := [] },
   mergeJson "rename_out_of_a_protected_folder" policy { plain with diff := [⟨some (pathOf ".github/ci.yml"), some (pathOf "docs/ci.yml")⟩] },
   mergeJson "rename_into_a_protected_folder" policy { plain with diff := [⟨some (pathOf "docs/ci.yml"), some (pathOf ".github/ci.yml")⟩] },
   mergeJson "protected_file_deleted" policy { plain with diff := [⟨some (pathOf "tools/AGENTS.md"), none⟩] },
   mergeJson "protected_file_created" policy { plain with diff := [⟨none, some (pathOf "tools/agents.MD")⟩] },
   mergeJson "protected_change_reverted_in_history" policy { plain with history := [[modify ".github/ci.yml"], [modify ".github/ci.yml"]] },
   mergeJson "protected_rename_undone_in_history" policy { plain with history := [[⟨some (pathOf "docs/x"), some (pathOf "a/AGENTS.md")⟩], [⟨some (pathOf "a/AGENTS.md"), some (pathOf "docs/x")⟩]] },
   mergeJson "ordinary_history" policy { plain with history := [[modify "docs/b.md"]] },
   mergeJson "unresolved_inline_thread" threads { good with threads := [⟨true, true⟩, ⟨true, false⟩] },
   mergeJson "resolved_inline_threads" threads { good with threads := [⟨true, true⟩] },
   mergeJson "general_discussion_stays_open" threads { good with threads := [⟨false, false⟩] },
   mergeJson "threads_not_required" policy { good with threads := [⟨true, false⟩] },
   mergeJson "threads_on_an_ordinary_path" threads { plain with threads := [⟨true, false⟩] }]

def pathChecks : List Json :=
  let check := fun (pattern path : String) =>
    mkObj [("pattern", toJson pattern), ("path", toJson path),
      ("expected", toJson (protectedPath [pathOf pattern] (pathOf path)))]
  [check ".github/**" ".github/ci.yml", check ".github/**" ".github", check ".github/**" "x/.github/ci.yml",
   check ".github/**" ".GitHub/CI.yml", check ".github/**" "./.github//ci.yml",
   check "**/AGENTS.md" "AGENTS.md", check "**/AGENTS.md" "a/b/agents.md", check "**/AGENTS.md" "a/AGENTS.md/x",
   check "a/**/z" "a/z", check "a/**/z" "a/b/c/z", check "a/**/z" "a/b/c", check "**" "any/file",
   check "docs/*.md" "docs/a.md", check "docs/*.md" "docs/.md", check "docs/*.md" "docs/a/b.md",
   check "docs/*.md" "docs/a.txt", check "docs/a*b*c" "docs/aXbYbZc", check "docs/a*b*c" "docs/acb",
   check "docs/*" "docs", check "docs/*.md" "docs/*x.md", check "docs/*.md" "docs/**.md",
   check "docs/[a].md" "docs/a.md", check "docs/a.md" "docs/../secret.md", check "docs/a.md" ""]

def writeVector (root : System.FilePath) (name : String) (cases : List Json) : IO Unit := do
  let data := mkObj [("schema_version", toJson 1), ("scenarios", toJson cases)]
  IO.FS.writeFile (root / (name ++ "_conformance.json")) (data.pretty ++ "\n")

def writeSuite (root : System.FilePath) (name : String) (parts : List (String × List Json)) : IO Unit :=
  let data := mkObj (("schema_version", toJson 1) :: parts.map fun (key, cases) => (key, toJson cases))
  IO.FS.writeFile (root / (name ++ ".json")) (data.pretty ++ "\n")

end GitFacet

def main (args : List String) : IO Unit := do
  let root := System.FilePath.mk (args.headD "../vectors")
  IO.FS.createDirAll root
  GitFacet.writeVector root "acl" GitFacet.policies
  GitFacet.writeVector root "periods" GitFacet.histories
  GitFacet.writeVector root "projection" ((List.range 10).map fun i => GitFacet.projectionJson (i+1))
  GitFacet.writeVector root "push" GitFacet.pushes
  GitFacet.writeSuite root "ci_policy" [("declarations", GitFacet.declarations),
    ("workflow_edits", GitFacet.workflowEdits), ("dispatches", GitFacet.dispatches),
    ("claims", GitFacet.claims), ("log_views", GitFacet.logViews)]
  GitFacet.writeSuite root "merge_protection" [("merges", GitFacet.merges), ("path_checks", GitFacet.pathChecks)]
