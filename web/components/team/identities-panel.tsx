"use client";

import { useState } from "react";
import { Bot, Loader2, Plus, Trash2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { suggestName, type LinkState, type PersonRow } from "@/lib/people";
import { inputClass, useIdentityChanges } from "./identity-changes";
import { Person } from "./person";
import { RemovalDialog } from "./removal-dialog";

const STATE: Record<LinkState, string> = { linked: "", email: "Recognized by email", waiting: "Waiting for first sign-in" };

export type PanelRepo = { id: string; name: string; superAdmin: boolean; myName: string | null; takenNames: string[] };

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
const stickyCell = "bg-card sm:sticky sm:left-0 sm:z-10";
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
  const { busy, change, landed, status } = useIdentityChanges();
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
                  <Person row={row} me={me} />
                </th>
                {repos.map((r) => (
                  <td key={r.id} className={repoCell}>
                    <RepoCell
                      row={row}
                      repo={r}
                      busy={busy}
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
                      <p className="truncate font-mono">{agent.name}</p>
                      <p className="text-xs text-muted-foreground">Service account</p>
                    </div>
                  </div>
                </th>
                {repos.map((r) => (
                  <td key={r.id} className={repoCell}>
                    {r.id === agent.repoId ? (
                      <div className="flex items-center justify-between gap-2">
                        <div className="min-w-0">
                          <p className="font-mono">{agent.name}</p>
                          <p className="text-xs text-muted-foreground">{agent.owner ? `Owned by ${agent.owner}` : "No owner"}</p>
                        </div>
                        {r.superAdmin && <Remove name={agent.name} repo={r} busy={busy} onClick={() => setRemoving({ repo: r, name: agent.name })} />}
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
          title={`Add ${open.who.name} to ${open.repo.name}`}
          suggested={suggestName(open.who, open.repo.takenNames)}
          busy={busy === "add"}
          onCancel={() => setAdding(null)}
          onSubmit={async (b) => {
            if (await change(open.repo.id, "add", { ...open.who.request, ...b })) setAdding(null);
          }}
        />
      )}
      {status}
      {removing && <RemovalDialog repoId={removing.repo.id} repoName={removing.repo.name} name={removing.name} onClose={() => setRemoving(null)} onCommitted={landed} />}
      {repos.some((r) => !r.superAdmin) && (
        <p className="text-xs text-muted-foreground">Only a repository&apos;s super-admins can add or remove identities there.</p>
      )}
    </div>
  );
}

function Remove({ name, repo, busy, onClick }: { name: string; repo: PanelRepo; busy: string | null; onClick: () => void }) {
  return (
    <Button variant="ghost" size="sm" disabled={!!busy} aria-label={`Remove ${name} from ${repo.name}`} title={`Remove from ${repo.name}`} onClick={onClick}>
      <Trash2 />
    </Button>
  );
}

function RepoCell({
  row,
  repo,
  busy,
  open,
  onAdd,
  onRemove,
}: {
  row: PersonRow;
  repo: PanelRepo;
  busy: string | null;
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
    <div className="flex items-center justify-between gap-2">
      <div className="min-w-0">
        <p className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span className="font-mono">{identity.name}</span>
          {identity.admin && <Badge variant="secondary">Super-admin</Badge>}
        </p>
        {STATE[identity.state] && <p className="text-xs text-muted-foreground">{STATE[identity.state]}</p>}
      </div>
      {repo.superAdmin && identity.name !== repo.myName && <Remove name={identity.name} repo={repo} busy={busy} onClick={() => onRemove(identity.name)} />}
    </div>
  );
}

function AdminCheckbox({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <label className="flex items-center gap-2 text-xs text-muted-foreground">
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} /> Super-admin (every right, edits .org/)
    </label>
  );
}

function AddPerson({
  title,
  suggested,
  busy,
  onCancel,
  onSubmit,
}: {
  title: string;
  suggested: string;
  busy: boolean;
  onCancel: () => void;
  onSubmit: (b: { name: string; admin: boolean }) => Promise<void>;
}) {
  const [name, setName] = useState(suggested);
  const [admin, setAdmin] = useState(false);
  return (
    <form
      className="space-y-3 rounded-lg border bg-muted/30 p-3"
      onSubmit={(e) => {
        e.preventDefault();
        void onSubmit({ name, admin });
      }}
    >
      <p className="text-sm font-medium">{title}</p>
      <label className="flex flex-wrap items-center gap-2 text-sm">
        Name in the repository
        <input autoFocus required value={name} onChange={(e) => setName(e.target.value.toLowerCase())} className={`${inputClass} w-40 bg-background font-mono`} />
      </label>
      <AdminCheckbox checked={admin} onChange={setAdmin} />
      <span className="flex gap-2">
        <Button type="button" variant="ghost" size="sm" onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" size="sm" disabled={busy || !name}>
          {busy ? <Loader2 className="animate-spin" /> : <Plus />}
          Add and commit
        </Button>
      </span>
    </form>
  );
}
