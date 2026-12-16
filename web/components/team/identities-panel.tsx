"use client";

import { useState } from "react";
import { Bot, MoreHorizontal, Plus, Trash2 } from "lucide-react";
import { ReviewCommit, type Commit } from "@/components/commit-dialog";
import { Badge } from "@/components/ui/badge";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Button } from "@/components/ui/button";
import { suggestName, type LinkState, type PersonRow } from "@/lib/people";
import { identitiesUrl, inputClass, useLanded } from "./identity-changes";
import { AccessSelect, defaultAccess, outlook } from "./add-to-repos";
import { Person } from "./person";
import type { RootAccess } from "@/lib/identities";
import { RemovalDialog } from "./removal-dialog";

const STATE: Record<LinkState, string> = { linked: "", email: "Recognized by email", waiting: "Waiting for first sign-in" };

export type PanelRepo = {
  id: string;
  name: string;
  superAdmin: boolean;
  myName: string | null;
  takenNames: string[];
  /** Repository admins only: whether someone newly listed, without rules of their own, sees anything (through `@all`). */
  newcomerSees?: boolean;
};

/** A service account: it belongs to one repository, so the same name elsewhere is another account. */
export type AgentRow = { repoId: string; name: string; owner?: string };

type Props = {
  /** Members and pending invitations of the workspace. */
  people: PersonRow[];
  agents: AgentRow[];
  /** User id of the reader. */
  me: string;
  /** One column each: the repositories whose directory the reader can see. */
  repos: PanelRepo[];
};

const rowClass = "[&>*]:border-b last:[&>*]:border-b-0";
const stickyCell = "bg-card sm:sticky sm:left-0 sm:z-20";
const nameCell = `px-3 py-2.5 font-normal ${stickyCell}`;
const repoCell = "border-l px-3 py-2.5";

/** How to add someone to a repository: a member by their account, an invited person by email. */
function addable({ member, invitation }: PersonRow) {
  if (member) return { name: member.name, email: member.email, request: { action: "add_member", userId: member.userId } };
  if (invitation) return { name: invitation.email, email: invitation.email, request: { action: "add_user", email: invitation.email } };
  return null;
}

/** Who the people and service accounts of the workspace are in each repository: one row each, one column per repository. */
export function IdentitiesPanel({ people, agents, me, repos }: Props) {
  const { landed, status } = useLanded();
  const [removing, setRemoving] = useState<{ repo: PanelRepo; name: string } | null>(null);
  const [adding, setAdding] = useState<{ row: string; repo: string } | null>(null);

  const open = (() => {
    const row = people.find((r) => r.key === adding?.row);
    const repo = repos.find((r) => r.id === adding?.repo && r.superAdmin);
    return row && repo && !row.identities[repo.id] && addable(row) ? { row, repo, who: addable(row)! } : null;
  })();

  return (
    <div className="space-y-4">
      <div className="overflow-x-auto rounded-lg border">
        <table className="w-full border-separate border-spacing-0 text-left text-sm">
          <thead>
            <tr className="text-xs text-muted-foreground [&>*]:border-b">
              <th scope="col" className={`min-w-52 px-3 py-2 font-medium ${stickyCell}`}>
                Identity
              </th>
              {repos.map((r) => (
                <th key={r.id} scope="col" className="min-w-48 border-l px-3 py-2 font-mono font-medium" title={r.name}>
                  <span className="block max-w-56 truncate">{r.name}</span>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {people.map((row) => (
              <tr key={row.key} className={rowClass}>
                <th scope="row" className={nameCell}>
                  <Person row={row} me={me} showSub />
                </th>
                {repos.map((r) => (
                  <td key={r.id} className={repoCell}>
                    <RepoCell
                      row={row}
                      repo={r}
                      open={open?.row.key === row.key && open.repo.id === r.id}
                      onAdd={() => setAdding({ row: row.key, repo: r.id })}
                      onRemove={(name) => setRemoving({ repo: r, name })}
                    />
                  </td>
                ))}
              </tr>
            ))}
            {agents.map((agent) => (
              <tr key={`${agent.repoId} ${agent.name}`} className={rowClass}>
                <th scope="row" className={nameCell}>
                  <div className="flex items-center gap-3">
                    <span className="flex size-8 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground">
                      <Bot className="size-4" />
                    </span>
                    <div className="min-w-0">
                      <p className="truncate font-mono text-xs font-medium">{agent.name}</p>
                      <p className="text-xs text-muted-foreground">Service account</p>
                    </div>
                  </div>
                </th>
                {repos.map((r) => (
                  <td key={r.id} className={repoCell}>
                    {r.id === agent.repoId ? (
                      <div className="group/cell flex items-center justify-between gap-2">
                        <div className="min-w-0">
                          <p className="font-mono text-xs font-medium">{agent.name}</p>
                          <p className="text-xs text-muted-foreground">{agent.owner ? `Owned by ${agent.owner}` : "No owner"}</p>
                        </div>
                        {r.superAdmin && <Remove name={agent.name} repo={r} onClick={() => setRemoving({ repo: r, name: agent.name })} />}
                      </div>
                    ) : (
                      <span className="text-muted-foreground" title="A service account belongs to a single repository">
                        –
                      </span>
                    )}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {open && (
        <AddPerson
          key={`${open.row.key} ${open.repo.id}`}
          who={open.who}
          repo={open.repo}
          onClose={() => setAdding(null)}
          onCommitted={(commit) => {
            setAdding(null);
            landed(commit);
          }}
        />
      )}
      {status}
      {removing && <RemovalDialog repoId={removing.repo.id} repoName={removing.repo.name} name={removing.name} onClose={() => setRemoving(null)} onCommitted={landed} />}
      {repos.some((r) => !r.superAdmin) && (
        <p className="text-xs text-muted-foreground">Only a repository&apos;s admins can add or remove identities there.</p>
      )}
    </div>
  );
}

/** A "…" button, shown while its cell (`group/cell`) is hovered or focused, with the removal in its menu. */
function Remove({ name, repo, onClick }: { name: string; repo: PanelRepo; onClick: () => void }) {
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        aria-label={`More actions for ${name} in ${repo.name}`}
        className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground opacity-0 hover:bg-muted hover:text-foreground focus-visible:opacity-100 group-hover/cell:opacity-100 data-popup-open:bg-muted data-popup-open:opacity-100"
      >
        <MoreHorizontal className="size-4" />
      </PopoverTrigger>
      <PopoverContent align="end" className="w-auto min-w-44">
        <button
          type="button"
          onClick={() => {
            setOpen(false);
            onClick();
          }}
          className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm text-destructive hover:bg-destructive/10"
        >
          <Trash2 className="size-3.5" />
          Remove from {repo.name}
        </button>
      </PopoverContent>
    </Popover>
  );
}

function RepoCell({
  row,
  repo,
  open,
  onAdd,
  onRemove,
}: {
  row: PersonRow;
  repo: PanelRepo;
  open: boolean;
  onAdd: () => void;
  onRemove: (name: string) => void;
}) {
  const identity = row.identities[repo.id];
  const who = addable(row);
  if (!identity)
    return (
      <div className="flex items-center justify-between gap-2">
        <span className="whitespace-nowrap text-muted-foreground">Not added</span>
        {repo.superAdmin && who && (
          <Button variant="outline" size="sm" aria-expanded={open} aria-label={`Add ${who.name} to ${repo.name}`} onClick={onAdd}>
            <Plus />
            Add
          </Button>
        )}
      </div>
    );
  return (
    <div className="group/cell flex items-center justify-between gap-2">
      <div className="min-w-0">
        <p className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span className="font-mono text-xs font-medium">{identity.name}</span>
          {identity.admin && (
            <Badge variant="secondary" title="Full access to the root folder: a repository admin, who can add people">
              Full access
            </Badge>
          )}
        </p>
        {STATE[identity.state] && <p className="text-xs text-muted-foreground">{STATE[identity.state]}</p>}
      </div>
      {repo.superAdmin && identity.name !== repo.myName && <Remove name={identity.name} repo={repo} onClick={() => onRemove(identity.name)} />}
    </div>
  );
}

function AddPerson({ who, repo, onClose, onCommitted }: { who: NonNullable<ReturnType<typeof addable>>; repo: PanelRepo; onClose: () => void; onCommitted: (commit: Commit) => void }) {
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
      body={{ ...who.request, name, access }}
      onClose={onClose}
      onCommitted={onCommitted}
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
