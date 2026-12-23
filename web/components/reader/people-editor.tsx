"use client";

import { useState } from "react";
import { Link2, Plus, Trash2 } from "lucide-react";
import { ReviewCommit } from "@/components/commit-dialog";
import { AccessSelect, defaultAccess, outlook, type PanelRepo } from "@/components/team/add-to-repos";
import { identitiesUrl, inputClass, useLanded } from "@/components/team/identity-changes";
import { Person } from "@/components/team/person";
import { RemovalDialog } from "@/components/team/removal-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import type { RootAccess } from "@/lib/identities";
import { suggestName, type Candidate, type DirectoryPerson } from "@/lib/people";

type Props = {
  repo: PanelRepo;
  people: DirectoryPerson[];
  /** People of the workspace who aren't in the repository yet. Empty for someone who can't add them. */
  candidates: Candidate[];
  /** User id of the reader. */
  me: string;
  /** The reader's name in the directory. */
  myName: string | null;
  /** The reader is a repository admin of this head: the server checks it again on every change. */
  editable: boolean;
};

const STATE: Record<DirectoryPerson["state"], string> = {
  linked: "",
  email: "Recognized by email",
  waiting: "Invited, waiting for first sign-in",
  unlinked: "No GitFacet account in this workspace",
  outside: "Linked to an account outside this workspace",
};

/** The people of a repository's `.org/identities.yaml`, each next to the GitFacet account it stands for. */
export function PeopleEditor({ repo, people, candidates, me, myName, editable }: Props) {
  const { landed, status } = useLanded();
  const [removing, setRemoving] = useState<string | null>(null);
  const [linking, setLinking] = useState<DirectoryPerson | null>(null);
  const [adding, setAdding] = useState<Candidate | null>(null);
  const members = candidates.filter((c) => c.userId);

  return (
    <div className="space-y-4">
      {editable && <AddPerson candidates={candidates} onPick={setAdding} />}
      <div className="overflow-x-auto rounded-lg border">
        <table className="w-full text-left text-sm">
          <thead>
            <tr className="border-b text-xs text-muted-foreground">
              <th scope="col" className="px-3 py-2 font-medium">
                Name in this repository
              </th>
              <th scope="col" className="px-3 py-2 font-medium">
                GitFacet account
              </th>
              {editable && (
                <th scope="col" className="px-3 py-2">
                  <span className="sr-only">Actions</span>
                </th>
              )}
            </tr>
          </thead>
          <tbody className="divide-y">
            {people.map((p) => {
              // An entry recognized by email can be bound for good to the account it matches.
              const linkable = p.state === "unlinked" ? members.length > 0 : p.state === "email";
              return (
                <tr key={p.name}>
                  <th scope="row" className="px-3 py-2.5 align-top font-normal">
                    <span className="flex flex-wrap items-center gap-2">
                      <span className="font-mono text-xs font-medium">{p.name}</span>
                      {p.admin && (
                        <Badge variant="secondary" title="Full access to the root folder: can add people and service accounts">
                          Full access
                        </Badge>
                      )}
                    </span>
                  </th>
                  <td className="px-3 py-2.5">
                    {p.person ? <Person row={p.person} me={me} showSub={editable} /> : p.email && <p className="text-sm">{p.email}</p>}
                    {STATE[p.state] && <p className="text-xs text-muted-foreground">{STATE[p.state]}</p>}
                  </td>
                  {editable && (
                    <td className="px-3 py-2.5 text-right whitespace-nowrap">
                      {linkable && (
                        <Button variant="outline" size="sm" aria-label={`Link ${p.name} to an account`} onClick={() => setLinking(p)}>
                          <Link2 />
                          Link account
                        </Button>
                      )}
                      {p.name !== myName && (
                        <Button variant="ghost" size="sm" aria-label={`Remove ${p.name}`} onClick={() => setRemoving(p.name)}>
                          <Trash2 />
                        </Button>
                      )}
                    </td>
                  )}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {status}
      {adding && (
        <AddDialog
          key={adding.key}
          who={adding}
          repo={repo}
          onClose={() => setAdding(null)}
          onCommitted={(commit) => {
            setAdding(null);
            landed(commit);
          }}
        />
      )}
      {linking && (
        <LinkDialog
          key={linking.name}
          entry={linking}
          members={linking.person?.member ? [{ key: linking.person.key, name: linking.person.member.name, email: linking.person.member.email, invited: false, userId: linking.person.member.userId }] : members}
          repoId={repo.id}
          onClose={() => setLinking(null)}
          onCommitted={(commit) => {
            setLinking(null);
            landed(commit);
          }}
        />
      )}
      {removing && <RemovalDialog repoId={repo.id} repoName={repo.name} name={removing} onClose={() => setRemoving(null)} onCommitted={landed} />}
    </div>
  );
}

const label = (c: Candidate) => `${c.name}${c.email && c.email !== c.name ? ` (${c.email})` : ""}${c.invited ? ", invited" : ""}`;

function AddPerson({ candidates, onPick }: { candidates: Candidate[]; onPick: (who: Candidate) => void }) {
  const [key, setKey] = useState("");
  const who = candidates.find((c) => c.key === key);
  if (candidates.length === 0) return <p className="text-sm text-muted-foreground">Everyone in the workspace is already in this repository.</p>;
  return (
    <form
      className="flex flex-wrap items-end gap-3"
      onSubmit={(e) => {
        e.preventDefault();
        if (who) onPick(who);
      }}
    >
      <label className="min-w-0 space-y-1 text-sm">
        <span className="block font-medium">Add someone from the workspace</span>
        <select required value={who ? key : ""} onChange={(e) => setKey(e.target.value)} className={`${inputClass} w-80 max-w-full`}>
          <option value="" disabled>
            Choose a person
          </option>
          {candidates.map((c) => (
            <option key={c.key} value={c.key}>
              {label(c)}
            </option>
          ))}
        </select>
      </label>
      <Button type="submit" disabled={!who}>
        <Plus />
        Add
      </Button>
    </form>
  );
}

type Dialog = Pick<React.ComponentProps<typeof ReviewCommit>, "onClose" | "onCommitted">;

function AddDialog({ who, repo, ...dialog }: { who: Candidate; repo: PanelRepo } & Dialog) {
  const [name, setName] = useState(() => suggestName(who, repo.takenNames));
  const [access, setAccess] = useState<RootAccess>(() => defaultAccess(repo));
  return (
    <ReviewCommit
      title={
        <>
          Add {who.name} to <span className="font-mono">{repo.name}</span>
        </>
      }
      url={identitiesUrl(repo.id)}
      body={{ ...(who.userId ? { action: "add_member", userId: who.userId } : { action: "add_user", email: who.email }), name, access }}
      {...dialog}
    >
      <label className="block space-y-1">
        <span className="text-xs text-muted-foreground">Name in the repository</span>
        <input autoFocus required value={name} onChange={(e) => setName(e.target.value.toLowerCase())} className={`${inputClass} w-full font-mono`} />
      </label>
      <div className="space-y-1">
        <label className="flex items-center gap-2 text-xs text-muted-foreground">
          Access to the root folder
          <AccessSelect repo={repo} value={access} onChange={setAccess} />
        </label>
        <p className="text-xs text-muted-foreground">{outlook(repo, access)}</p>
      </div>
    </ReviewCommit>
  );
}

function LinkDialog({ entry, members, repoId, ...dialog }: { entry: DirectoryPerson; members: Candidate[]; repoId: string } & Dialog) {
  const [userId, setUserId] = useState(members[0].userId!);
  return (
    <ReviewCommit
      title={
        <>
          Link <span className="font-mono">{entry.name}</span> to a GitFacet account
        </>
      }
      url={identitiesUrl(repoId)}
      body={{ action: "link_member", name: entry.name, userId }}
      {...dialog}
    >
      <label className="block space-y-1">
        <span className="text-xs text-muted-foreground">Account</span>
        <select value={userId} onChange={(e) => setUserId(e.target.value)} className={`${inputClass} w-full`}>
          {members.map((m) => (
            <option key={m.key} value={m.userId}>
              {label(m)}
            </option>
          ))}
        </select>
      </label>
      <p className="text-xs text-muted-foreground">
        This account gets everything <span className="font-mono">{entry.name}</span> can open in this repository.
      </p>
    </ReviewCommit>
  );
}
