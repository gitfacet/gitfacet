# How it works

This page describes the mechanism: the vocabulary, the permission model, how a facet is computed,
how reads and writes flow, and what a correct implementation guarantees. It gives the textbook
version of each step. Each step is annotated with the identifiers of the problems it hides, for
example `→ P-05`; they are described in [hard-problems.md](hard-problems.md).

## 1. Vocabulary

| Term | Meaning |
|---|---|
| Source repository | The one authoritative repository, hosted on the company's existing Git host. Every path, every commit. |
| Object | An item stored by Git: a blob (file content), a tree (the listing of one folder), or a commit. Each object is named by the hash of its content. |
| Tree | The listing of a folder: names, modes and hashes of the files and subfolders it contains. A commit points to one root tree. |
| Principal | Who a right is given to: a person, a service account (for example an AI agent), or a group. |
| Role | `read`, `write` or `admin`, each including the ones before it. |
| Permissions state | The content of all permission files at a given commit. Each commit of the source has one. |
| Readable set | The paths a principal may read in a given permissions state. |
| Projection | The operation that turns the source history into a history restricted to a readable set. |
| Facet | The result of projecting the source for one set of rights: a repository of its own, with its own commits and identifiers. |
| Gateway | The server clients talk to. It authenticates them, resolves their rights, serves their facet and receives their pushes. |
| Head | The latest commit of a branch. |

## 2. The permission model

Rules live in the source repository as plain YAML files (a simple key-value text format).

```text
.org/users.yaml          directory of people and service accounts, mapping each name
                         to its sign-in identity
.org/groups/<name>.yaml  one file per group: a list of member names
<folder>/.permissions    who may read, write or administer this folder and below
```

A `.permissions` file:

```yaml
version: 2
inherit: true        # false: ignore the rights inherited from parent folders
grants:
  "@engineering": write
  alice: admin
  "@all": read       # built-in group: every signed-in principal in the directory
```

Resolution of the role of principal U on path P, given one permissions state:

```text
role = none
for each folder F from the root down to the folder containing P:
    if F has a .permissions file:
        if F.inherit == false: role = none
        role = max(role, strongest grant in F that names U, a group of U, or @all)
return role
```

Consequences of this rule:

- No access by default. A principal no grant names gets nothing.
- The strongest role wins. A deeper folder can never lower a role, except by `inherit: false`,
  which closes a folder: only its own grants and those below it apply.
- The permission files are content like any other. `D/.permissions` is readable by whoever may
  read `D`, and changing it requires `admin` on `D`. `.org/` is readable by whoever may read the
  root folder. Repository admins are the principals granted `admin` in the root `.permissions`;
  only they may change `.org/`.

`read` lets a principal clone and fetch a folder with its history. `write` lets them push changes
to files in it. `admin` adds the right to change the folder's `.permissions`.
`→ P-08, P-09, P-26`

## 3. Projecting a commit and a history

### Visibility over time

Rights change over history, so "readable" has to be defined per commit, not once for the whole
history:

- A path is visible in a commit of a facet if it is readable in that commit's permissions state
  **and in every later state** up to the head the facet is built for.
- A grant therefore makes a path visible from the granting commit onward. It never reveals what
  the path contained before.
- A revoke removes the path from the whole facet history, past included.
- A file renamed from a readable path to a path the reader may not see takes its old path's
  history with it: the old path must disappear from the earlier commits too.

`→ P-01, P-03, P-35`

### Filtering a tree

```text
filter_tree(tree, prefix, visible):
    entries = []
    for entry in tree, in Git's canonical order:
        path = prefix + entry.name
        if entry is a folder:
            if visible covers path or something below it:
                sub = filter_tree(entry.tree, path + "/", visible)
                if sub is not empty: entries.append(entry with tree = sub)
        else if visible(path):
            entries.append(entry)            # same blob hash, same mode
    if entries == tree.entries: return tree  # unchanged subtree keeps its hash
    return write_tree(entries)
```

File contents are never rewritten: a visible file keeps its blob hash, so the same file has the
same hash in the source and in every facet that can read it. Empty folders vanish, as in Git
itself. `→ P-07, P-11, P-31`

### Rewriting the history

The textbook projection walks the source commits from oldest to newest and keeps a map from
source commit to facet commit.

```text
project(source_commits_oldest_first, rules_history):
    facet_of = {}                                    # source commit -> facet commit or none
    for c in source_commits_oldest_first:
        visible = visible_paths_at(c, rules_history) # section "Visibility over time"
        tree    = filter_tree(c.tree, "", visible)
        parents = dedupe([facet_of[p] for p in c.parents if facet_of[p] exists])  # → P-04
        if tree is empty and parents is empty:
            facet_of[c] = none                       # nothing visible yet
        else if len(parents) == 1 and tree == parents[0].tree:
            facet_of[c] = parents[0]                 # no visible change: drop the commit
        else:
            facet_of[c] = write_commit(
                tree      = tree,
                parents   = parents,
                author    = c.author,                # name, email, date, timezone kept
                committer = c.committer,
                message   = c.message)               # kept as written
    return facet_of
```

Each surviving commit keeps its author, committer, dates and message. A commit that changed
only hidden paths disappears, message included. A commit that changed both visible and hidden
paths survives, reduced to its visible changes. `→ P-01, P-02, P-04, P-05, P-06, P-10`

The facet's branch head is `facet_of[source head]`. Running `project` twice on the same inputs
must produce the same objects with the same hashes, and so must updating a facet commit by
commit as the source grows. `→ P-05, P-36, P-37`

## 4. One derived repository per facet

Each distinct set of rights gets its own facet, stored as its own Git repository. To the client
it is an ordinary repository: `git clone`, `git fetch`, `git log`, `git blame`, `git push` behave
as usual. Commit identifiers differ from the source and from other facets, because trees differ.

Principals whose rights produce the same projection share one facet. In the example of the
[README](README.md), Bob and Erin both read only `docs/`, so they clone the same repository and
see the same identifiers. `→ P-10, P-11, P-32`

## 5. Architecture

```text
   people, agents, CI                 gateway                          storage
  +--------------+  HTTPS   +--------------------------+      +-----------------------+
  | git clone    | -------> | 1. authenticate          |      | facet repositories    |
  | git fetch    |          | 2. resolve identity in   | ---> |  {docs/}              |
  | git push     | <------- |    the directory         |      |  {docs/, hr/}         |
  +--------------+          | 3. resolve rights        |      |  {docs/, finance/} …  |
                            | 4. route to the facet    |      +----------+------------+
                            | 5. serve / check & replay|                 | derived from
                            +------------+-------------+                 |
                                         | reads and writes              |
                                         v                               |
                            +--------------------------+                 |
                            | source repository        | <---------------+
                            | on the existing Git host |
                            +--------------------------+
```

- **Client**: stock `git` with a credential helper that obtains a token from the company's
  sign-in provider. `→ P-29`
- **Gateway**: speaks the Git smart HTTP protocol. It authenticates, maps the sign-in identity
  to a directory entry, resolves rights from the rules at the source head, and serves or
  receives on behalf of the caller. `→ P-11, P-12, P-14, P-33`
- **Facet repositories**: derived state. They can be deleted and rebuilt from the source.
  `→ P-31, P-37, P-38`
- **Source repository**: stays on the existing host. Pull requests, CI and admin access keep
  working there. Changes made directly on the host are picked up like any other commit.
  `→ P-22, P-40`

## 6. The read path

```text
on fetch(caller, branch):
    principal = directory_lookup(authenticate(caller))   → P-29
    H         = source.head(branch)                      → P-33
    rules     = rules_at(H)                              → P-08
    facet     = facet_for(rights(principal, rules))      → P-10
    bring facet up to date with H and rules              → P-28, P-32, P-33
    serve facet with standard git upload-pack            → P-11, P-12, P-13
```

The gateway never rewrites a response from the source. It serves an ordinary repository that
contains only the caller's facet. Every other interface that shows repository content (a web
file browser, search, an API, an AI assistant connector) has to follow the same path.
`→ P-15, P-16`

## 7. The write path

```text
on push(caller, branch, old, new, pack):
    principal = directory_lookup(authenticate(caller))
    H         = source.head(branch)                      → P-18
    rules     = rules_at(H)                              # never the pushed commits' rules
    require new descends from the caller's facet head    → P-22
    for c in commits(old..new), oldest first:
        require c has exactly one parent                 → P-25
        for path in changed_paths(c):
            require role(principal, path, rules) >= write   → P-20
            if path is a permission file:
                require role(principal, folder(path), rules) == admin
                require the resulting rules are valid    → P-26
        require all changed paths of c have the same readers → P-21
    if any check failed: refuse everything, write nothing  → P-14

    base = H
    for c in commits(old..new), oldest first:
        tree = full_tree(base) with c's visible changes applied   → P-19
        base = write_commit(tree, parent = base,
                            author = c.author, committer = c.committer,
                            message = c.message)
    write base to the source branch                      → P-22, P-24
    update the caller's facet and every impacted facet   → P-23, P-32
    report the outcome to the client                     → P-24
```

The replay is what makes writes safe for hidden content. The client's tree lacks every path it
cannot read; applying only its changes onto the full source tree keeps those paths intact.

If the replayed commit, projected back for the caller, gives exactly the commit the client
pushed, the client's history and the facet agree and the next fetch is a no-op.
`→ P-23`

## 8. Permission changes

A change of rules is an ordinary commit that edits `.org/` or a `.permissions` file. Its effect
on facets depends on its direction.

| Change | Effect on the facet | Effect on existing clones |
|---|---|---|
| Grant: a principal gains read on a path | The path appears from the granting commit onward. Earlier commits are unchanged. | Fast-forward: `git pull` adds commits, nothing is rewritten. |
| Revoke: a principal loses read on a path | The path disappears from the whole history. Every commit from the first one that touched it is rewritten. | Forced update: the client's branch is replaced. Content already received stays on the client's disk. |
| Rename into a folder the reader cannot see | The old path's history disappears for that reader, as for a revoke. | Forced update. |
| Group membership change | Same as a grant or a revoke for each member concerned, all at once. | As above, per member. |
| Principal removed from the directory | No facet is served to them any more. | Nothing new is received. |

A grant after a revoke starts a new visible period: the content of the earlier period does not
come back. `→ P-27, P-28, P-29, P-30, P-32`

## 9. Guarantees a correct implementation holds

1. **No object outside the facet.** A reader never receives a blob, tree or commit, a file or
   folder name, or a commit message that is not part of their facet, whatever they ask for and
   however they ask. `→ P-01 to P-17`
2. **Rules are read at the current head.** Every read and every write is decided on the rules
   of the source head it serves or writes on, never on cached or older rules, and never on rules
   introduced by the commits being pushed. `→ P-18, P-28, P-33`
3. **Writes never touch hidden content.** A push changes only paths the pusher may write, and
   leaves every other path exactly as it is in the source. `→ P-19, P-20`
4. **All or nothing.** A push is accepted whole or refused whole. `→ P-24, P-25`
5. **Truthful outcome.** A push reported accepted is in the source; a push reported refused is
   not. When the outcome cannot be known, the client is told so. `→ P-24`
6. **The source is the single source of truth.** Facets are derived. Any facet can be deleted
   and rebuilt from the source without changing what anyone may read. `→ P-36, P-37`
7. **Determinism.** The same source history and the same rights produce the same facet commit
   identifiers, whether built in one pass or commit by commit, today or after a rebuild.
   `→ P-05, P-37, P-39`
8. **Grant is a fast-forward.** Gaining access never rewrites history a client already has.
   `→ P-27`
9. **Revoke takes effect at the next operation.** After a commit that revokes access lands, no
   later read serves the revoked content. `→ P-28, P-29`
10. **Fail closed.** When the rules cannot be read, a facet cannot be computed, or its state
    cannot be verified, the gateway serves nothing rather than serving more.
    `→ P-08, P-35, P-36`

Each guarantee is easy to state. [hard-problems.md](hard-problems.md) describes what it takes
to hold each of them while the source moves, rules change, and many clients read and write at
once.
