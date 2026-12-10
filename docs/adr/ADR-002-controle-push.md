# ADR-002 — Push control: refusals without leaks, code priority, hidden subfolder preserved

**Status:** accepted, December 9, 2026. The push is not built yet: today, every `git push` answers 403.

## Context

A push arrives through a filtered view: the person does not see the hidden folders, but their commit must be replayed into the complete upstream. Two risks:

1. Revealing, through a refusal message, the existence of a hidden path.
2. Erasing, through a `git rm -r` of a visible folder, a hidden subfolder the person could not see (scenario S07).

## Decision

1. **Single refusal format.** One line per reason (at most 20, then `… et N autres`, "… and N others"):
   `remote: git-acl: refusé : <path> : <code> : <explanation>`.
   The quoted path is always a path the person sees or has just pushed, never a hidden path.
2. **Strict priority between the three main codes.** For a given path, only the first applicable reason is returned:
   1. `non-autorise`: the person is not allowed to write at this location. The explanation is always identical (`écriture non autorisée sur ce chemin`, "write not authorized on this path"), whether the path exists or not, whether it is hidden or only read-only;
   2. `format`: invalid permission file or reserved name (`files:`, `push_mode`, `history_on_grant`, `owners`, `.org/groups/all.yaml`, `.org/agents.yaml`);
   3. `lecteurs-differents`: a single commit touches folders that do not have the same readers; it must be split, otherwise its message would be shown to people who only see part of the change. This check only runs if the push has no `non-autorise` refusal.
   The other codes (`branche`, `avance-rapide`, `fusion`, `fichier-trop-gros`, `push-trop-gros`, `amont`) apply to the whole push, not to a path.
3. **All or nothing.** A single refusal rejects the whole push; the upstream stays strictly unchanged.
4. **Hidden subfolder preserved (S07, option A).** `git rm -r <visible folder>` is accepted if the person is allowed to write in that folder: the visible content is deleted and any hidden subfolder is kept as is in the upstream (same tree identifier).
5. **Linear history, a single branch.** Only `main` is accepted; no merge commit.

## Consequences

- Accepted limitation: a person who can write in a folder can guess whether a hidden name exists there (pushing to a free name is accepted, to a hidden name refused). This is inherent to write control and documented in the specification.
- Replaying the push into the upstream goes through josh (inverse operation of the filter), verified in Phase 0 ([`tests/phase0/`](../../tests/phase0/README.md)).
- The E2E suite checks each refusal on both sides (client and upstream): [`banc-e2e`](../../openspec/specs/banc-e2e/spec.md).
- Specification: [`controle-push`](../../openspec/specs/controle-push/spec.md).

## Rejected alternatives

- **Refuse S07** (forbid deleting a folder that contains a hidden subfolder): the refusal would reveal the existence of the subfolder.
- **Also delete the hidden subfolder**: loss of data the person could not see.
- **Detailed refusal messages** (quoting the hidden folder or the missing group): information leak.
