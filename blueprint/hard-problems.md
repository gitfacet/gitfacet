# Hard problems

[how-it-works.md](how-it-works.md) gives the textbook version of each step. This page lists the
problems that the textbook version leaves open. Each one is grounded in a property of Git or in a
scenario that a real deployment meets. The page describes problems only: it gives no solution
and recommends no approach.

Each problem has a stable identifier, tags, and three parts:

- **Situation**: a concrete scenario;
- **Why it is hard**: the requirements that pull against each other;
- **If you get it wrong**: what users observe.

Tags: `confidentiality` (something leaks), `integrity` (history or content becomes wrong),
`availability` (the service stops answering), `performance` (it answers too slowly),
`usability` (users cannot work normally).

Running example: the source repository contains `docs/` (readable by everyone), `hr/` (read and
written by the HR group: Carol, Claire and Dave), `hr/salaries/` (a closed folder,
`inherit: false`, readable by Carol only), `finance/` (administered by Alice) and
`users/<name>/` (one private folder per person). Bob is an engineer who reads `docs/` only.

Families:

- [A. Projection correctness](#a-projection-correctness): P-01 to P-10
- [B. Confidentiality at the storage and protocol level](#b-confidentiality-at-the-storage-and-protocol-level): P-11 to P-17
- [C. The write path](#c-the-write-path): P-18 to P-25
- [D. Permission changes over time](#d-permission-changes-over-time): P-26 to P-30
- [E. Scale](#e-scale): P-31 to P-35
- [F. Operations](#f-operations): P-36 to P-40
- [Checklist](#checklist)

---

## A. Projection correctness

### P-01 · Visibility is a property of the whole history, not of the current tree

Tags: `confidentiality`, `integrity`

**Situation.** `hr/salaries/grid.md` has three versions. At commit G, Dave is added to the group
that reads `hr/salaries/`. Dave clones. He must see the folder from G onward, in its state at G,
and nothing of the two earlier versions: not their content, not the messages of commits that only
touched that folder before G. Later, at commit R, Dave is removed; at commit G2 he is added back.
His facet must show the folder from G2 only, and a file written between R and G2 appears only in
its state at G2.

**Why it is hard.** Readability depends on the permissions state of every commit between a
commit and the head, not only on the commit itself. Filtering each commit with the rules at the
head is wrong (it reveals pre-grant history); filtering each commit with its own rules is wrong
too (it keeps content that a later revoke must remove). The rules themselves are spread over many
files at many commits, and group membership lives in other files that change independently.

**If you get it wrong.** Content from before a grant, or from a revoked period, is in the
reader's clone. `git log -p -- hr/salaries` shows it.

**Questions your design must answer.** How do you compute, for each commit of a long history,
which paths are visible to a set of rights, given every later rules change? What happens to the
commits between a revoke and a re-grant?

### P-02 · Commit messages and metadata cross folder boundaries

Tags: `confidentiality`

**Situation.** A repository admin commits "Salary review and new onboarding doc", touching
`hr/salaries/grid.md` and `docs/onboarding.md`. Bob reads `docs/` only. The commit survives in
his facet, reduced to the `docs/` change, with its original message. In another case, a commit
was accepted when `docs/a.md` and `docs/b.md` had the same readers; later `docs/b.md` is moved
into `hr/salaries/`. The old commit now mixes a visible path and a hidden one, and its message
mentions both. Merge commits created on the Git host typically carry messages that name the
merged branch and the pull request number.

**Why it is hard.** A commit has one message for all its paths. Dropping the commit loses a
visible change; keeping it keeps the message. Rewriting messages breaks the identity of the
commit for users who already have it, and cannot be done reliably on free text. Preventing mixed
commits at write time does not cover commits made directly on the host, nor commits that become
mixed after a later move or restriction.

**If you get it wrong.** A hidden folder name, a person's name, or the subject of a confidential
change is readable in `git log` by people who may not read the folder.

### P-03 · Renames carry history across a boundary

Tags: `confidentiality`, `integrity`

**Situation.** `docs/plan.md` has three versions, readable by Bob. Commit C moves it with
`git mv` to `hr/salaries/plan.md`. After C, the file is hidden from Bob, but its three earlier
versions sit under its old path in commits Bob can see. Variants: a folder of several files is
moved at once; a file is moved twice (`docs/` to `hr/`, then `hr/` to `hr/salaries/`); the
destination folder is closed later; a new, unrelated file is created at the old path; a file is
moved out of a closed folder and back.

**Why it is hard.** Git does not record renames. It detects them when comparing two trees, from
identical or similar content. An exact rename (same content, new path) can be detected reliably;
a rename with edits in the same commit, a delete in one commit followed by an add in the next, or
a copy followed by a delete, are indistinguishable from unrelated files. Masking the old path's
history requires walking history and attributing each version to the file that was moved, file
by file, without masking unrelated files that once used the same path. Every masked path changes
the earlier commits of the facet.

**If you get it wrong.** Either the moved file's history stays readable under its old path, or
unrelated files disappear from history, or identifiers change unpredictably.

**Questions your design must answer.** Which renames do you treat as moves, and what do you tell
users about the others? How far back do you look?

### P-04 · Merge commits

Tags: `confidentiality`, `integrity`

**Situation.** A feature branch is created before Dave is granted `hr/salaries/`. On the branch,
Carol edits `hr/salaries/grid.md`. After the grant at commit G on `main`, the branch is merged on
the Git host with a merge commit M. In Dave's facet, the folder must start at G. But M has two
parents, and the second parent's line of history contains versions of the folder from before G.

**Why it is hard.** A merge joins two lines of history whose commits were made under different
permissions states. Projecting each parent independently can bring pre-grant or revoked content
back through the side branch. Simplifying the parents (dropping those with no visible change,
those that become duplicates, those that become ancestors of each other) changes the shape of the
history and must still be deterministic. Rights over time are naturally defined along one line
of history, while the content history is a graph.

**If you get it wrong.** Hidden or pre-grant content arrives through the second parent of a
merge; or the facet history takes a different shape on each rebuild; or a merge on the host makes
a facet impossible to serve.

### P-05 · Identifiers must never change unless the content does

Tags: `integrity`, `usability`, `availability`

**Situation.** Bob's facet is built incrementally as commits arrive. One night the facet store is
lost and rebuilt from the source in one pass. If a single byte differs in one rebuilt commit, its
identifier differs, and so does the identifier of every commit after it. Bob's next `git fetch`
reports a forced update; his local commits no longer apply; every clone of that facet breaks
the same way.

**Why it is hard.** A commit hash covers its exact bytes: header order, the encoding of names,
dates and timezone offsets, the message bytes, optional headers, and its parents' hashes. Any
difference between two code paths (incremental and full, old and new version, two machines)
changes the result. Determinism has to hold across every event that changes a facet: new commits,
grants, revokes, renames, merges, and rebuilds started at different points in history.

**If you get it wrong.** Clients see forced updates that no permission change explains, local
work stops applying, and pushes are refused because the client's base no longer exists.

### P-06 · Objects that point back to the source

Tags: `confidentiality`, `integrity`

**Situation.** Carol signed her commits with a cryptographic signature. The signature covers the
commit's original tree hash; the projected commit has a different tree, so the signature no
longer verifies. An annotated tag points to a source commit. A commit message produced by
`git revert` contains "This reverts commit 1f3a…", the hash of a source commit; one produced by
`git cherry-pick -x` names the source commit it was copied from.

**Why it is hard.** Git objects refer to each other by hash, and a facet changes the hashes.
Signatures cannot be rewritten without the signer's key. Tags, notes and other references point
to source objects that do not exist in the facet, or whose facet equivalent differs per facet.
Hashes quoted inside free-text messages cannot be translated reliably and can name commits that
are hidden.

**If you get it wrong.** Signature checks fail in facets; tags point to objects the reader may
not have, or are served unfiltered; a message reveals that a hidden commit exists.

### P-07 · Symbolic links, submodules and other special entries

Tags: `confidentiality`, `integrity`

**Situation.** `docs/link` is a symbolic link whose target is `../hr/salaries/grid.md`. Its
blob content is that target path, so a reader of `docs/` learns the name of a hidden file even
though the link is not followed. `docs/vendor` is a submodule: the tree records the hash of a
commit in another repository, and `.gitmodules` records that repository's URL.

**Why it is hard.** These entries are kept as they are by the projection, because they are
ordinary entries in a visible folder. Their content refers to paths, commits or repositories
outside the facet. Clients on different operating systems interpret them differently.

**If you get it wrong.** Hidden names appear inside visible files; a submodule reference reveals
another repository; a link written through a facet points into a hidden folder.

### P-08 · Invalid or missing rules in history and at the head

Tags: `confidentiality`, `availability`

**Situation.** An existing repository with years of history adopts permissions at commit M: the
commits before M have no permission files. Later, someone edits a `.permissions` file directly on
the host and commits invalid YAML at commit X, fixed at commit Y. Another day, the head itself
carries an invalid file.

**Why it is hard.** Every commit needs a permissions state to be projected. Treating "no rules"
or "invalid rules" as "no restriction" leaks; treating it as "nothing readable" can cut history
for everyone or make the whole repository unavailable. An invalid state at the head affects every
read and every write at once, and the people able to fix it must still be able to see why.

**If you get it wrong.** History from before the adoption is served to everyone; or one bad file
takes the repository offline with no way for its admins to find the cause; or the service
silently falls back to older rules.

### P-09 · The rules are content too

Tags: `confidentiality`

**Situation.** `hr/salaries/.permissions` lists who reads the salary folder. Claire, who reads
`hr/` but not `hr/salaries/`, must not see that file. `.org/users.yaml` lists every person and
service account; `.org/groups/` lists group members. To compute Claire's facet, the system must
read all of these files, including those Claire may not see.

**Why it is hard.** The projection reads the full rules to decide what each reader sees, and the
rule files are themselves filtered by the rules they define. Group files and the directory are
shared by every folder. The names of groups and people appear in grants inside folders whose
readers differ.

**If you get it wrong.** A reader learns who has access to a folder they cannot see, that a
closed folder exists, or the full membership of the company directory.

### P-10 · When are two sets of rights the same facet?

Tags: `confidentiality`, `performance`

**Situation.** Bob and Eve both read exactly `docs/` today. Eve was granted `docs/` at commit G;
Bob has always read it. Their current rules look identical, but their facets differ before G.
Conversely, two rule sets that are written differently (a direct grant and a group grant) can
give exactly the same visible history. Later, Eve's sign-in account is reassigned to another
person whose rights happen to be identical.

**Why it is hard.** Sharing a facet between principals saves work and storage only if their
visible histories are identical over the whole history, not only at the head. Comparing the
current rules is not enough; comparing every rules state is expensive. Sharing must also never
mix up who a principal is.

**If you get it wrong.** Two principals with different histories of rights share a facet and one
of them sees the other's earlier period; or every principal gets a separate facet and work
multiplies with headcount.

---

## B. Confidentiality at the storage and protocol level

### P-11 · Shared object storage opens a path to hidden objects

Tags: `confidentiality`

**Situation.** Bob knows the hash of an old version of `hr/salaries/grid.md`, read from a log
line, a screenshot or a former role. He runs `git fetch origin <hash>`. He also tries the hash of
a source commit, the hash of a commit that is an ancestor of his facet head but not its tip, an
abbreviated hash, and a request that asks for several objects at once.

**Why it is hard.** Storing a separate full copy of every object per facet multiplies storage by
the number of facets. Any scheme that shares objects between repositories places hidden objects
where the serving process can reach them. Git servers can be configured to accept requests for
objects that no advertised branch points to, and some features need that. A request is refused
only if every layer that can read the shared storage refuses it, including after upgrades and
configuration changes.

**If you get it wrong.** A reader downloads a hidden object by its hash. Nothing in the normal
use of Git shows the leak.

**Questions your design must answer.** Which objects can the process that serves Bob read? Which
requests can reach them? What prevents a configuration change from reopening that path?

### P-12 · Shallow clones, partial clones and protocol negotiation

Tags: `confidentiality`, `availability`

**Situation.** An agent runs `git clone --depth 1`, then `git fetch --deepen`. Another runs
`git clone --filter=blob:none`; its later commands fetch missing file contents on demand, by
hash. During a fetch, the client sends the hashes of commits it already has, and the server
answers which of them it shares.

**Why it is hard.** Each feature changes which objects are sent and how they are named in the
request. A partial clone legitimately asks for objects by hash, the kind of request that P-11
must refuse for hidden objects. Git has more than one protocol version, each with its own
capabilities. Refusing these features breaks common tools; accepting them widens what a request
can express.

**If you get it wrong.** A filtered or shallow request returns hidden objects; or the
negotiation reveals whether the server stores a given object; or common agent tooling fails
because a feature is refused.

**Questions your design must answer.** Does any answer of your server depend on objects outside
the caller's facet?

### P-13 · Branch names, tags and the reference list

Tags: `confidentiality`

**Situation.** Carol creates a branch `hr/layoffs-2027` to prepare a document in `hr/salaries/`.
When Bob runs `git ls-remote`, the server lists the references he may see. The source also has
tags, a default branch pointer, and references created by the Git host for pull requests.

**Why it is hard.** Reference names are not inside any folder, so folder rules do not cover them.
A branch exists for everyone who can read any of its content, but its name was chosen by one
author. Each branch has its own head and therefore its own rules, which can differ from the
default branch. A branch that contains nothing visible for a reader must disappear without the
reader being able to tell it exists.

**If you get it wrong.** A branch name discloses a confidential project; a tag or host-created
reference points to unfiltered history; a reader learns that a hidden branch exists.

### P-14 · Refusals and timing tell what exists

Tags: `confidentiality`, `usability`

**Situation.** Claire may write `hr/` but cannot see `hr/salaries/`. She pushes a file
`hr/salaries/x.md`, then `hr/anything/x.md`. If the first push is refused and the second
accepted, she has learned that `hr/salaries` exists and is closed to her. She can run the test
without writing anything, by adding to each push a path she knows will be refused. Error
messages, refusal reasons and response times can each carry the same signal.

**Why it is hard.** Checking writes requires telling the pusher that something is refused, and
users need actionable messages. A refusal that names a reason, a role or an existing path leaks;
a refusal that says nothing is unusable. Some of this signal is inherent to any write check in a
folder where hidden names can exist; the rest depends on making hidden and non-existent paths
produce identical answers, in content and in timing.

**If you get it wrong.** Push errors reveal hidden names, roles or existence; or users cannot
tell why a push failed.

### P-15 · Every other read interface

Tags: `confidentiality`

**Situation.** Besides Git, the product has a web file browser, a search box, an API and a
connector that lets an AI assistant read files. A natural way to build them is to read the
source repository directly through the Git host's API and check permissions in the interface.

**Why it is hard.** Each interface that reads the source is a second implementation of the
visibility rules. It must apply the same rules, at the same head, with the same history
semantics, for the caller and not for whoever is viewing on their behalf. A search index built
over file contents must not return results, snippets or counts from files the caller cannot read.
A check done in the browser protects nothing.

**If you get it wrong.** The web interface or the assistant shows a file that the same person's
clone does not contain; search results reveal hidden content.

### P-16 · Caches shared between callers

Tags: `confidentiality`

**Situation.** Alice and Bob share a facet on `main`, but Alice can also see a feature branch.
A response prepared for Alice is reused for Bob. Separately, a corporate proxy between the
client and the gateway caches HTTP responses.

**Why it is hard.** Caching is the main lever for performance, and any cache keyed on less than
the full set of inputs to a decision (identity, rules, head, branch) can serve one caller's
answer to another. HTTP intermediaries cache by default unless told not to.

**If you get it wrong.** One caller receives another caller's branch list or objects.

### P-17 · Logs, telemetry and upstream error text

Tags: `confidentiality`

**Situation.** A push is refused by the Git host with an error message that quotes a path
under `hr/salaries/`. The gateway logs the request, including the rule expression it computed
for the caller. Logs are shipped to an observability tool that the whole engineering team reads.

**Why it is hard.** Diagnosing problems needs detail; the detail is exactly the hidden structure.
Messages from the host and from Git can contain paths, branch names or object hashes, and passing
them through to the client or the logs leaks them.

**If you get it wrong.** Hidden paths, group names or rules appear in client output or in logs
read by people outside the folder.

---

## C. The write path

### P-18 · Which head, and which rules, decide a push

Tags: `integrity`, `confidentiality`

**Situation.** Claire fetches at head H1, where she may write `hr/`. While she works, an admin
removes her write right in commit H2, made directly on the host. Claire pushes. In another case,
Claire pushes two commits: the first edits `hr/.permissions` to make herself `admin`, the second
creates `hr/private/.permissions`.

**Why it is hard.** The rules that decide a push must be the rules of the head the push will be
written on, not those the client saw, not those cached by the gateway, and never those introduced
by the pushed commits themselves. The head can move at any moment, through the gateway or
directly on the host, including between the moment rules are read and the moment the write
happens.

**If you get it wrong.** A revoked person writes after the revoke; a person grants themselves a
right and uses it in the same push.

### P-19 · Replaying without touching hidden content

Tags: `integrity`

**Situation.** `hr/archive/` contains `2025.md` and a closed subfolder `hr/archive/confidential/`
that Claire cannot see. Claire runs `git rm -r hr/archive` and pushes. Her commit's tree has no
`hr/archive/` at all.

**Why it is hard.** The client's tree is a filtered tree; taken literally, it deletes every path
the client cannot see. The server has to turn "the changes the client made to what it sees" into
"the same changes applied to the full tree", including deletions of folders that contain hidden
parts, mode changes, and renames, without ever taking a hidden path from the client.

**If you get it wrong.** A push from a facet deletes or overwrites hidden content in the source.

### P-20 · Paths that collide with hidden paths

Tags: `confidentiality`, `integrity`

**Situation.** Claire, who writes `hr/`, pushes a file named `hr/salaries` (a file with the name
of the hidden folder), then `hr/Salaries/plan.md` (differing only by case), then a name that
differs from a hidden one only by Unicode encoding of an accented letter. Bob pushes a symbolic
link `docs/link` pointing to `../hr/salaries/grid.md`, and a submodule.

**Why it is hard.** The pusher cannot see the paths their push collides with. On macOS and
Windows, file systems treat names that differ only by case as the same file by default, and some
treat different Unicode encodings of a name as the same file. A collision can overwrite a hidden
folder, make clones unusable on some systems, or reveal through the refusal that the hidden path
exists (P-14).

**If you get it wrong.** A visible write replaces a hidden folder; clones break on some operating
systems; a link or submodule written through a facet points into hidden content.

### P-21 · A commit's message reaches every reader of every path it touches

Tags: `confidentiality`, `usability`

**Situation.** Carol commits "Raise for Dave" touching `hr/salaries/grid.md` and
`docs/team.md`, then pushes. Everyone who reads `docs/` would see that message. Variants: Carol
moves `hr/notes.md` into `hr/salaries/` and edits it in the same commit; Carol moves two files
into two folders with different readers in one commit.

**Why it is hard.** Preventing this at write time means comparing the readers of every path in a
commit, in the permissions state the commit produces, and refusing commits that mix audiences.
Refusals must not reveal readers of paths the pusher cannot see (P-14). Moves are a special case:
a move changes two paths with different readers by nature. Users have to understand and follow
the rule.

**If you get it wrong.** Confidential context leaks through messages; or ordinary commits are
refused with no clear way to fix them.

### P-22 · The source keeps moving during a push

Tags: `integrity`, `usability`

**Situation.** Bob pushes a change to `docs/`. While the gateway checks it, three things can
happen: Carol's push to `hr/salaries/` lands first (a change Bob cannot see); Alice's push to
`docs/` lands first (a change Bob can see); someone merges a pull request or pushes directly on
the host. In the first case Bob's facet has not changed and he cannot pull anything new.

**Why it is hard.** A push is checked and replayed on a specific head; by the time it is written,
the head may have moved. Writing over a moved head loses someone else's work; refusing every push
whose head moved forces users to pull changes they cannot see, which they cannot do. Writers
outside the gateway do not coordinate with it.

**If you get it wrong.** Concurrent work is lost or overwritten; or pushes fail repeatedly for
reasons the user cannot act on.

### P-23 · The pusher must see their own commit

Tags: `usability`, `integrity`

**Situation.** Bob pushes commit `b5`. The gateway replays it on the source as `c5`, then
projects `c5` back into Bob's facet. If the projected commit is not byte-identical to `b5`, Bob's
local branch and his facet diverge right after a successful push. In another case, Bob's push
edits a `.permissions` file that changes what Bob himself can read.

**Why it is hard.** The commit the client created and the commit the server derives go through
two different paths (client to source, source to facet) that must meet exactly: same tree, same
metadata, same parent. When a push changes the pusher's own rights, they cannot meet, and the
client has to be told how to realign.

**If you get it wrong.** After every push, users get a diverged branch and must rebase or
re-clone.

### P-24 · Knowing whether a push landed

Tags: `integrity`, `usability`

**Situation.** The gateway sends Bob's replayed commit to the Git host. The connection drops
before the answer arrives. Or the host answers with an error, but the commit was applied. Or the
host refuses because of a branch protection rule, with an error text that names other branches.
Bob's client is waiting for a status.

**Why it is hard.** A write to a remote system can succeed while its acknowledgement is lost.
Reporting failure for a write that landed leads users to push again; reporting success for a
write that did not land loses work. Reading the result back takes time, the head may already
have moved past the commit, and the client connection may close while the gateway waits.

**If you get it wrong.** A push is reported refused although it is in the source, or reported
accepted although it is not; duplicate commits appear after retries.

### P-25 · Pushes that are not a plain fast-forward

Tags: `integrity`, `confidentiality`

**Situation.** Bob runs `git pull` without `--rebase`, which creates a merge commit, then pushes.
Another user force-pushes after amending a commit. An agent pushes a new branch, deletes one, or
pushes a tag. A client sends push options (`git push -o …`) that the Git host interprets.

**Why it is hard.** A merge pushed from a facet joins histories whose hidden parts the client
never saw, and can splice content from before a grant (P-04). A force push from a facet rewrites
commits that also carry hidden changes. Branch creation needs a base that the creator can see.
Every operation the gateway forwards with its own credentials inherits the gateway's power over
the source.

**If you get it wrong.** A force push erases hidden commits; a merge brings back revoked
content; an option forwarded to the host bypasses the checks.

---

## D. Permission changes over time

### P-26 · Rule changes have to be valid before they land

Tags: `availability`, `confidentiality`

**Situation.** Alice, admin of `finance/`, pushes a `.permissions` with a typo in a group name.
An admin deletes a group file still referenced by a folder, removes the last repository admin,
or closes a folder without granting `admin` to anyone inside it. Someone else edits the rules
directly on the host.

**Why it is hard.** A rule change affects every reader and writer of the folder at the next
operation. An invalid state at the head must fail closed (P-08), so a single bad commit can make
a repository unavailable. Validation has to cover the whole resulting state (directory, groups
and every `.permissions`), across all the commits of a push in order, and changes that bypass the
gateway are not validated at all.

**If you get it wrong.** One malformed file takes the repository offline; a closed folder ends
up with nobody able to change it; a rule that cannot be read is silently ignored.

### P-27 · A grant must extend history, not rewrite it

Tags: `usability`, `confidentiality`, `performance`

**Situation.** Dave cloned before being granted `hr/salaries/` at commit G. He runs
`git pull --ff-only`. The command must succeed: his existing commits keep their identifiers and
the folder appears in a new commit. A fresh clone must have exactly the same head.

**Why it is hard.** The new rules differ from the old ones, so a naive projection treats the
facet as a new one and recomputes it. The pre-grant history must stay identical, byte for byte,
while the post-grant history includes the folder. Several successive grants must each remain a
fast-forward.

**If you get it wrong.** Every grant forces a rewrite for everyone it touches; or a grant reveals
pre-grant history.

### P-28 · A revoke must take effect before the next read

Tags: `confidentiality`, `availability`, `performance`

**Situation.** At 10:00, an admin removes Carol from the group that reads `hr/salaries/`, by a
commit pushed directly on the Git host. At 10:00 and a few seconds, Carol runs `git fetch`. Her
facet on the gateway still contains the folder. Separately, a folder readable by everyone is
closed: every facet that read it has to be rewritten.

**Why it is hard.** A revoke rewrites the whole history of every affected facet. Until the new
facet exists, the old one must not be served, and the new one may take time to compute. The
change may arrive from the host without notice. A facet that becomes empty must be served as
empty, never replaced by its previous state.

**If you get it wrong.** A revoked person keeps fetching new content of the folder; or every
revoke makes the repository unavailable for everyone it touches while facets are recomputed.

### P-29 · Identity changes: removal, reassignment, service accounts

Tags: `confidentiality`, `usability`

**Situation.** Eve leaves the company and is removed from `.org/users.yaml`. Her email address is
later reassigned to a new hire. An AI agent runs under a service account whose token was issued
before a revoke and has not expired. A person who owns several agents changes team.

**Why it is hard.** The gateway receives a sign-in token and must map it to a directory entry at
the current head, on every operation. Email addresses get reused; stable identifiers from the
sign-in provider differ per provider. Tokens already issued remain valid until they expire unless
something checks the directory again. Group changes alter the rights of many principals in one
commit.

**If you get it wrong.** A new account inherits a former employee's access; a removed principal
keeps reading until its token expires; a reassigned identity reuses another person's facet.

### P-30 · Users and agents must survive a rewritten history

Tags: `usability`, `confidentiality`

**Situation.** Carol's facet is rewritten after a revoke. Her clone has two unpushed commits:
one edits `docs/notes.md`, still visible; the other edits a file that just became hidden. Her
next `git fetch` shows `(forced update)`. `git pull` without options fails. Her disk still holds
every object of the old history.

**Why it is hard.** Rewriting is the only way to remove content from a facet's history, and Git
clients treat a rewrite as a conflict. Local work has to be moved onto the new history, and work
on now-hidden files cannot be pushed. A rewritten history shares no commit with the old one, so
the next fetch transfers about as much as a fresh clone. Content already received cannot be
erased from a client by the server; it stays until the user expires their reflog and runs garbage
collection.

**If you get it wrong.** Users lose local work, agents get stuck on fetch errors, or people
believe that revoked content was removed from their machines when it was not.

---

## E. Scale

### P-31 · Large repositories

Tags: `performance`, `availability`

**Situation.** The source has a long history, many files and some large binaries. A new facet is
requested for the first time; a reader clones it; a revoke on a folder present since the first
commit forces a facet to be recomputed from the start.

**Why it is hard.** A first projection walks the whole history and builds new trees and commits
for every commit with a visible change. A clone then has to pack and send the facet's objects;
for large facets, producing and transferring the pack takes longer than filtering. Storing each
facet as a full copy multiplies the storage of the source by the number of facets; sharing
storage brings back P-11. Git servers rely on per-repository data structures and object layouts
to answer clones quickly, and each facet is a separate repository.

**If you get it wrong.** The first clone of a facet, or the first fetch after a revoke, takes
long enough that clients time out; storage grows with the number of facets.

### P-32 · Many facets

Tags: `performance`, `availability`

**Situation.** The company has many teams, many personal folders and many agents with narrow
grants, so the number of distinct facets is large. Someone commits to `docs/`, which everyone
reads: every facet changes. Someone adds a person to a group: every facet of that group's members
changes. Someone closes a folder that everyone could read: every facet is rewritten.

**Why it is hard.** The cost of a commit is not proportional to its size but to the number of
facets that can see it. Updating every impacted facet when the commit lands makes writes slower
as the company grows; leaving facets behind moves the cost and the correctness risk to the next
read. Unaffected facets must cost nothing, which requires knowing which facets a change touches
without computing them.

**If you get it wrong.** Pushes to shared folders get slower with every new facet; or the first
reader after each commit waits; or a common change saturates the service.

### P-33 · Every read has to be fresh

Tags: `performance`, `availability`, `confidentiality`

**Situation.** An agent runs `git fetch` in a loop. Each fetch must reflect the current source
head, because a revoke may have landed one second earlier (P-28). The source lives on a Git host
that publishes recommended request rates, may slow down repositories that exceed them, and sends
change notifications that can be late or lost.

**Why it is hard.** Confirming the current head and rules costs a round trip to the host on every
operation. Skipping it serves stale and possibly revoked content; doing it naively makes every
no-op fetch slow and multiplies load on the host. Notifications from the host are hints, not
proof. When the host is unreachable, the gateway has to choose between serving possibly stale
data and refusing.

**If you get it wrong.** Revoked content is served after a revoke; or no-op fetches are slow; or
the host throttles the repository; or an outage of the host becomes an outage of every facet.

### P-34 · Bursts of agent activity

Tags: `performance`, `availability`, `usability`

**Situation.** At 9:00, many coding agents start their tasks, clone their facets, and push their
results at roughly the same time, mostly to `main`. Each push that fails is retried.

**Why it is hard.** Pushes to one branch are serialized at the source: each is checked and
replayed against the head left by the previous one. A slow push holds others in line; a queue
that refuses work generates retries that cost as much as the work. Refusing must be cheaper than
accepting, or refusals alone saturate the service. Long operations hit idle timeouts in proxies
and load balancers if nothing is sent. Reads must keep working while writes queue.

**If you get it wrong.** Pushes take minutes; a burst makes the whole service unavailable,
health checks included; connections are cut mid-push and the outcome is unknown (P-24).

### P-35 · Histories and rule histories keep growing

Tags: `performance`, `availability`, `confidentiality`

**Situation.** The repository gains commits every day. Each grant adds a new period to someone's
visibility, each exact rename into a closed folder adds a mask on an old path, and rename
detection needs to look back through history. After a year, one principal has received rights on
many folders at many different commits.

**Why it is hard.** Work that depends on history length (rename detection, rules history, a
revoke's rewrite) grows without bound. Every bound you put on that work is a point where the
system must stop, and stopping must fail closed, never by serving a wider view or ignoring an old
rule.

**If you get it wrong.** Operations get slower month after month; or a limit is reached and the
system either stops serving a repository or silently drops a restriction.

---

## F. Operations

### P-36 · Crashes in the middle of an update

Tags: `integrity`, `confidentiality`, `availability`

**Situation.** The gateway is updating Bob's facet after a push: it has written new objects and
is moving the facet's branch, along with whatever records which source commit the facet
reflects. The process is killed. On restart, the facet branch may point to the new commit while
the record says the old one, or the reverse.

**Why it is hard.** A facet update involves several pieces of state that must change together.
Git updates each reference atomically, but a set of related changes is only consistent if the
design makes it so. After a crash, the system must detect inconsistent facets before serving
them, without trusting the state it is checking.

**If you get it wrong.** A facet is served in a state that matches neither the old rules nor the
new; a crash after a revoke leaves the old facet in service.

### P-37 · Rebuilding from the source

Tags: `availability`, `integrity`

**Situation.** The disk that holds the facets fails, or a bug is found in the projection and
every facet must be recomputed. A backup of the facets exists, from last night.

**Why it is hard.** Facets are derived state, so they can be rebuilt, but a rebuild must give the
same identifiers (P-05), take long enough to matter at scale (P-31, P-32), and must not serve
anything until each facet is verified. A restored backup reflects old rules; it cannot be trusted
until checked against the current source and rules.

**If you get it wrong.** Every client gets a forced update after a recovery; the service is down
for the length of a full rebuild; a restored backup serves revoked content.

### P-38 · Maintenance under live traffic

Tags: `availability`, `performance`

**Situation.** Every push and every facet update adds pack files. Git slows down as pack files
accumulate and needs periodic repacking and garbage collection. Meanwhile, clients are cloning:
a clone in progress is reading pack files that a repack wants to replace.

**Why it is hard.** Maintenance is required to keep Git fast, costs CPU, memory and disk, and
competes with live requests. Removing objects too early breaks reads in progress or deletes
objects still needed by a facet; never removing them grows storage. With many facets, maintenance
work multiplies.

**If you get it wrong.** Clones fail during maintenance; pushes stall behind a repack; disk fills
up.

### P-39 · Upgrades

Tags: `integrity`, `usability`, `availability`

**Situation.** A new version of the projection fixes a corner case in rename handling. Deploying
it changes the projection of some commits. The Git version on the server is upgraded too, with
new defaults.

**Why it is hard.** Any change to the projection that alters even one facet commit changes the
identifiers of every later commit in that facet (P-05). Correctness fixes and stable identifiers
pull in opposite directions. A new Git version can change defaults that matter for P-11 and P-12.

**If you get it wrong.** An upgrade forces a rewrite on many clients at once; a server upgrade
silently reopens a path to hidden objects.

### P-40 · Audit, authorship and the host's own access paths

Tags: `confidentiality`, `integrity`

**Situation.** Bob pushes a commit whose declared author is Carol; Git takes author names from
the client's configuration. An auditor asks who read `finance/` last quarter. A repository admin
on the Git host lifts branch protection and pushes directly; a CI job and a third-party app on
the host read the whole source.

**Why it is hard.** Commit authorship in Git is a claim, not a proof. The gateway knows who
pushed, but the commit records whoever the client says. Reads leave no trace in Git itself. The
source stays on a host where admins, automation and integrations have access to everything, and
the facets protect only what goes through the gateway.

**If you get it wrong.** The history attributes changes to the wrong person; nobody can answer an
access review; a direct write on the host bypasses every check described in this catalogue.

---

## Checklist

| ID | Title | Failure class |
|---|---|---|
| P-01 | Visibility is a property of the whole history | Leak of pre-grant or revoked content |
| P-02 | Commit messages and metadata cross folder boundaries | Leak through messages |
| P-03 | Renames carry history across a boundary | Leak of moved files' history; wrong history |
| P-04 | Merge commits | Leak through side branches; unstable history |
| P-05 | Identifiers must never change unless the content does | Every clone broken |
| P-06 | Objects that point back to the source | Broken signatures; leak through references |
| P-07 | Symbolic links, submodules and other special entries | Leak of hidden names |
| P-08 | Invalid or missing rules in history and at the head | Leak or repository outage |
| P-09 | The rules are content too | Leak of who has access |
| P-10 | When are two sets of rights the same facet? | Leak between principals; cost multiplied |
| P-11 | Shared object storage opens a path to hidden objects | Hidden object fetched by hash |
| P-12 | Shallow clones, partial clones and protocol negotiation | Leak through protocol features |
| P-13 | Branch names, tags and the reference list | Leak through names |
| P-14 | Refusals and timing tell what exists | Leak of existence; unusable errors |
| P-15 | Every other read interface | Leak through web, search or assistants |
| P-16 | Caches shared between callers | One caller served another's answer |
| P-17 | Logs, telemetry and upstream error text | Leak through logs and errors |
| P-18 | Which head, and which rules, decide a push | Write authorized by stale or self-granted rules |
| P-19 | Replaying without touching hidden content | Hidden content deleted |
| P-20 | Paths that collide with hidden paths | Hidden content overwritten; broken clones |
| P-21 | A commit's message reaches every reader of every path it touches | Leak through messages; blocked users |
| P-22 | The source keeps moving during a push | Lost work; pushes failing |
| P-23 | The pusher must see their own commit | Diverged branch after every push |
| P-24 | Knowing whether a push landed | Wrong push outcome |
| P-25 | Pushes that are not a plain fast-forward | Hidden commits erased; checks bypassed |
| P-26 | Rule changes have to be valid before they land | Repository outage |
| P-27 | A grant must extend history, not rewrite it | Needless rewrites; leak of pre-grant history |
| P-28 | A revoke must take effect before the next read | Revoked content served; outage on revoke |
| P-29 | Identity changes: removal, reassignment, service accounts | Access inherited or kept |
| P-30 | Users and agents must survive a rewritten history | Lost work; false sense of erasure |
| P-31 | Large repositories | Slow first clone; storage growth |
| P-32 | Many facets | Writes slow with growth; saturation |
| P-33 | Every read has to be fresh | Stale reads or host throttling |
| P-34 | Bursts of agent activity | Pushes take minutes; outage |
| P-35 | Histories and rule histories keep growing | Slowdown; dropped restriction |
| P-36 | Crashes in the middle of an update | Inconsistent facet served |
| P-37 | Rebuilding from the source | Forced updates; long outage; stale backup served |
| P-38 | Maintenance under live traffic | Failed clones; stalled pushes |
| P-39 | Upgrades | Mass rewrite; reopened leak |
| P-40 | Audit, authorship and the host's own access paths | Wrong attribution; checks bypassed |
