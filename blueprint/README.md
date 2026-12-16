# GitFacet Blueprint: Git with folder permissions

This blueprint explains how to give one Git repository folder-level read and write permissions,
so that each person or AI agent clones only the folders they may read, with plain `git`. It is
written by GitFacet, which runs a hosted service built on this approach,
[GitFacet Cloud](https://gitfacet.com). It explains the mechanism and catalogues the problems a
correct implementation has to solve; GitFacet's own solutions to those problems are not
described here.

Three files:

- this page: the whole idea on one page;
- [how-it-works.md](how-it-works.md): the mechanism, complete for rules that do not change, and
  what each change of rules must mean;
- [hard-problems.md](hard-problems.md): the catalogue of problems behind each step, and what
  giving up each requirement costs.

## Why Git has no read permissions

Git hosts control access per repository: you can read all of it or none of it. Two properties of
Git make finer control impossible inside a single repository.

1. **A clone carries everything.** `git clone` copies every commit, every version of every file
   and every commit message reachable from the branches it fetches. There is no server-side
   notion of "this user may fetch the repository but not this folder".
2. **A commit identifier covers the entire tree.** A commit's identifier (its hash) is computed
   from its content: the root tree (the listing of every folder and file at that commit), its
   parent commits, its author and committer with their dates, and its message. The tree hash, in
   turn, covers every file below it. Remove one folder from a commit and you get a different
   tree, so a different commit, so different identifiers for every commit that descends from it.

Client-side features do not change this. A sparse checkout only decides which files are written
to the working directory; the objects are still fetched or fetchable. A partial clone lets the
client ask for less; the server still holds and serves everything the client asks for.

The consequence: **a folder cannot be hidden from someone without giving them a different
history.** Each audience needs its own history, made of its own commits, containing only what it
may read. The rest of this design follows from that one fact.

## The concept

- **One source repository.** The company keeps a single repository on its existing Git host. It
  remains the single source of truth.
- **Permission rules live in the repository.** Plain text files next to the content say who may
  read, write or administer each folder. Changing access is a commit, reviewable as a diff.
- **A facet is the projection of the source for one set of rights.** It is a derived repository,
  a sub-repo, that contains exactly the paths that set of rights may read, with their visible
  history, and nothing else: no hidden file, no hidden folder name, no message of a commit that
  only touched hidden paths.
- **Identical rights over the whole history share a facet.** Two people share a facet only if
  their rights were identical at every commit of the history, including when each grant
  happened. They then receive the same facet, with the same commit identifiers. Two people with
  the same rights today, granted at different commits, get different facets.
- **Clients use plain `git`.** A facet is served as an ordinary Git repository over HTTPS. The
  client needs no plugin and does not know it is talking to a facet.
- **A push to a facet is replayed onto the source.** The server checks each changed path against
  the pusher's write rights, rebuilds the commits on top of the full source tree (so hidden
  content is preserved), writes them to the source, and updates every facet that can see the
  change.

## A worked example

The source has three folders: `docs/`, `hr/` and `finance/`. Alice may read `docs/` and `hr/`.
Bob and Erin may read only `docs/`. Four commits land on the source (permission files omitted;
rules unchanged throughout):

```text
source (all paths)

  c1 -- c2 -- c3 -- c4
  |     |     |     +- "Update intro"         edits docs/intro.md
  |     |     +------- "New leave policy"     edits hr/handbook.md
  |     +------------- "Q3 budget"            edits finance/budget.xlsx
  +------------------- "Initial import"       adds docs/intro.md, hr/handbook.md,
                                              finance/budget.xlsx
```

Projecting the source for Alice keeps `docs/` and `hr/`. Commit `c2` touched only
`finance/`, so it has no visible change for her and disappears, message included:

```text
facet {docs/, hr/}  (Alice)

  a1 -------- a3 -- a4
  |           |     +- "Update intro"         docs/intro.md
  |           +------- "New leave policy"     hr/handbook.md
  +------------------- "Initial import"       docs/intro.md, hr/handbook.md
```

Projecting for Bob keeps only `docs/`. Commits `c2` and `c3` disappear. Erin has always had the
same rights as Bob, so she clones the same facet and sees the same identifiers `b1` and `b4`:

```text
facet {docs/}  (Bob, Erin)

  b1 -------------- b4
  |                 +- "Update intro"         docs/intro.md
  +------------------- "Initial import"       docs/intro.md
```

`a1`, `b1` and `c1` are three different commits with three different identifiers, because their
trees differ. File contents are not rewritten: `docs/intro.md` has the same content hash in all
three histories. Author, dates and message of each surviving commit are kept.

If Bob edits `docs/intro.md` and pushes commit `b5` on top of `b4`, the server checks that Bob
may write `docs/intro.md`, rebuilds the change on top of `c4` with `hr/` and `finance/`
untouched, writes the result `c5` to the source, and extends each facet: Bob's facet gets a
commit whose identifier equals his `b5`, Alice's facet gets `a5`.

## How it works

The details, with pseudocode, are in [how-it-works.md](how-it-works.md).

1. Read the permission files (`.org/` and one `.permissions` file per folder) and resolve, for
   each person, the set of paths they may read and write, at every commit.
2. Group people whose rights are identical over the whole history, grant dates included; each
   group gets one facet.
3. Project the source history for each facet: filter each commit's tree to the visible paths,
   reuse file contents as they are, rewrite the commits with their original metadata, drop
   commits with no visible change.
4. Serve each facet to clients as an ordinary repository of its own (a sub-repo). How facets are
   stored is one of the open problems (P-11, P-31).
5. Put a gateway in front: it authenticates the client, resolves its rights, and serves the
   right facet with standard Git.
6. On push: check every changed path against write rights, replay the commits onto the full
   source tree, write to the source, update the impacted facets.
7. When rules change, recompute the affected facets: a grant extends a facet, a revoke rewrites
   its history.

## What makes it hard

[hard-problems.md](hard-problems.md) catalogues the problems behind these steps: for each one, a
scenario, the requirements that pull against each other, and what users observe when it goes
wrong. Some come from Git itself, others from requirements this design takes on; its closing
section says what relaxing each requirement costs.

| Family | Problems | What failure looks like |
| --- | --- | --- |
| [Projection correctness](hard-problems.md#a-projection-correctness) | 10 | A file, folder name or commit message reaches someone who may not read it; facet identifiers change on rebuild and every clone breaks |
| [Confidentiality at the storage and protocol level](hard-problems.md#b-confidentiality-at-the-storage-and-protocol-level) | 8 | A hidden object is fetched by its hash; a branch name, an error message or another interface reveals what should be hidden; one repository's data reaches another |
| [The write path](hard-problems.md#c-the-write-path) | 9 | Hidden content is deleted, overwritten or copied into a visible path; a write is authorized under rules that no longer hold; a push is reported refused although it landed |
| [Permission changes over time](hard-problems.md#d-permission-changes-over-time) | 6 | A revoked person keeps fetching new content; a new account inherits an old one's access; users lose local work after a rewrite |
| [Scale](hard-problems.md#e-scale) | 7 | Pushes take minutes; one commit to a shared folder triggers work for every facet; a lagging copy serves a revoked view; a burst stalls the service |
| [Operations](hard-problems.md#f-operations) | 5 | A crash leaves a facet inconsistent; a rebuild changes every identifier; logs leak hidden paths |
| [Around the repository](hard-problems.md#g-around-the-repository) | 4 | Facet users cannot get review or CI; large files bypass the rules; the gateway's credential exposes everything; content cloned before adoption stays out there |

## When you need this, and when you do not

This design solves one specific need: **one history, many audiences, with plain Git on both
read and write.** It fits content whose folders are usable on their own, such as a knowledge
base, documents, agent memory or configuration. A codebase whose build needs the whole tree
gains less from hiding parts of it. Simpler options cover narrower needs.

- **Separate repositories.** If each audience maps to a stable set of folders and changes rarely
  cross those boundaries, separate repositories with host permissions are simpler and well
  understood. They cost atomic cross-folder commits, a single history, and moving a file between
  audiences without losing its history.
- **Submodules.** A submodule is a separate repository referenced from a parent repository, so
  each can have its own host permissions. The parent records the submodule's path and the
  commit identifier it points to, so readers of the parent learn that the submodule exists and
  which commit it is at. Each submodule is still all-or-nothing.
- **Sparse checkout and partial clone.** These reduce what a client writes to disk or downloads
  by default. They are chosen by the client, so they are not an access control.
- **CODEOWNERS and branch protection rules.** These control who must review or may merge changes
  to which paths. They control writes, not reads: everyone who can read the repository can read
  every path.
- **Scoped host tokens for agents.** On GitHub, fine-grained personal access tokens, deploy keys
  and app installation tokens are scoped to repositories and to kinds of permission, not to
  folders: a token that can read a repository's contents can read all of them.
- **One-way filtered mirrors.** A history-filtering tool such as `git filter-repo`, or a
  repository-transformation tool such as Copybara, can produce a copy of the repository
  restricted to some folders, published as a separate repository. This works for a fixed, small
  number of audiences. Bringing changes back is a separate import step, not a `git push`, and
  each change of rights means rerunning the filter and republishing a rewritten history.
- **Filtering proxies.** A proxy can project a repository on the fly and map pushes back to it.
  [Josh](https://josh-project.dev/docs/) is the open-source example: it offers "repo filtering
  as a service", its filtered repositories support both fetch and push, and it applies pushed
  commits back to the right place upstream. A projection tool is one component of this design;
  who may see which view, how rules change over time and what the server may reveal are decided
  around it.
- **Encrypting files in the repository.** File contents become unreadable without a key, but
  file names, folder structure, sizes, commit messages and history remain visible to everyone,
  and removing someone's key does not re-encrypt what they already have.

You need facets when the audiences overlap, change over time, and must all be able to commit:
for example a company knowledge base where every team and every agent reads and writes the
folders it is allowed to, in one repository.

## Building it, or using a service

A full implementation of this design includes:

- a projection engine whose output is byte-for-byte reproducible and correct under grants,
  revokes, moves and merges;
- a gateway that speaks the Git protocol, authenticates people and agents, and never serves an
  object outside the caller's facet;
- a write path that checks, replays and writes safely while the source keeps moving;
- storage, maintenance, recovery and upgrades for many facets.

A reduced design gives up some requirements to remove whole groups of problems; the
[closing section of the catalogue](hard-problems.md#reducing-the-scope-what-each-shortcut-gives-up)
lists what each shortcut costs.

Whoever runs the gateway, your own team or a hosted provider, holds read and write access to the
whole source repository ([P-48](hard-problems.md#p-48--the-gateways-own-access)).

The catalogue also works as an evaluation checklist for any implementation of this design,
[GitFacet Cloud](https://gitfacet.com) included: ask how it answers each entry.
