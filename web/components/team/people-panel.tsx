"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Loader2, Mail, Plus, Send, Trash2, User } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { suggestName, type LinkState, type PersonRow } from "@/lib/people";
import { CopyUserId } from "./copy-user-id";
import { inputClass, post, useIdentityChanges } from "./identity-changes";
import { RemovalDialog } from "./removal-dialog";
import { RevokeInvitation } from "./revoke-invitation";

const STATE: Record<LinkState, string> = {
  linked: "",
  email: "Recognized by email",
  waiting: "Waiting for first sign-in",
  other_issuer: "Linked to another sign-in service",
  outside: "Linked to an account outside this workspace",
  incomplete: "No account or email: matches nobody",
};

export type PanelRepo = { id: string; name: string; superAdmin: boolean; myName: string | null; takenNames: string[] };

type Props = {
  rows: PersonRow[];
  /** User id of the reader. */
  me: string;
  workspaceAdmin: boolean;
  /** One column each: the repositories whose directory the reader can see. */
  repos: PanelRepo[];
};

const stickyCell = "bg-card sm:sticky sm:left-0 sm:z-10";

/** How to add someone to a repository: a member by their account, an invited person by email. */
function addable({ member, invitation }: PersonRow) {
  if (member) return { name: member.name, email: member.email, request: { action: "add_member", userId: member.userId } };
  if (invitation) return { name: invitation.email, email: invitation.email, request: { action: "add_user", email: invitation.email } };
  return null;
}

/** One row per person: their role in the workspace, then who they are in each repository. */
export function PeoplePanel({ rows, me, workspaceAdmin, repos }: Props) {
  const { busy, change, landed, status } = useIdentityChanges();
  const [removing, setRemoving] = useState<{ repo: PanelRepo; name: string } | null>(null);
  const [adding, setAdding] = useState<{ row: string; repo: string } | null>(null);

  const open = (() => {
    const row = rows.find((r) => r.key === adding?.row);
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
                Person
              </th>
              <th scope="col" className="px-3 py-2 font-medium">
                Workspace
              </th>
              {repos.map((r) => (
                <th key={r.id} scope="col" className="min-w-48 border-l px-3 py-2 font-mono font-medium" title={r.name}>
                  <span className="block max-w-56 truncate">{r.name}</span>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr key={row.key} className="[&>*]:border-b last:[&>*]:border-b-0">
                <th scope="row" className={`px-3 py-2.5 font-normal ${stickyCell}`}>
                  <Person row={row} me={me} />
                </th>
                <td className="px-3 py-2.5">
                  <Workspace row={row} admin={workspaceAdmin} />
                </td>
                {repos.map((r) => (
                  <td key={r.id} className="border-l px-3 py-2.5">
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
        <p className="text-xs text-muted-foreground">Only a repository&apos;s super-admins can add or remove people there.</p>
      )}
    </div>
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
      {repo.superAdmin && identity.name !== repo.myName && (
        <Button
          variant="ghost"
          size="sm"
          disabled={!!busy}
          aria-label={`Remove ${identity.name} from ${repo.name}`}
          title={`Remove from ${repo.name}`}
          onClick={() => onRemove(identity.name)}
        >
          <Trash2 />
        </Button>
      )}
    </div>
  );
}

function initials(name: string): string {
  const parts = name.split(/[\s@.]+/).filter(Boolean);
  return parts.slice(0, 2).map((p) => p[0]!.toUpperCase()).join("") || "?";
}

function Person({ row, me }: { row: PersonRow; me: string }) {
  const { member, invitation } = row;
  const identity = Object.values(row.identities)[0];
  const title = member?.name ?? invitation?.email ?? identity?.name ?? "";
  const detail = member ? (member.email !== member.name ? member.email : null) : !invitation ? identity?.email : null;
  return (
    <div className="flex min-w-0 items-center gap-3">
      {member?.imageUrl ? (
        // eslint-disable-next-line @next/next/no-img-element -- remote avatar, external host
        <img src={member.imageUrl} alt="" className="size-8 shrink-0 rounded-full object-cover" />
      ) : (
        <span className={`flex size-8 shrink-0 items-center justify-center rounded-full text-xs font-medium ${member ? "bg-muted" : "border border-dashed text-muted-foreground"}`}>
          {member ? initials(member.name) : invitation ? <Mail className="size-3.5" /> : <User className="size-3.5" />}
        </span>
      )}
      <div className="min-w-0">
        <div className="flex items-center gap-1">
          <p className="truncate text-sm font-medium">
            {title}
            {member?.userId === me && <span className="font-normal text-muted-foreground"> (you)</span>}
          </p>
          {member && <CopyUserId id={member.userId} name={member.name} />}
        </div>
        {detail && <p className="truncate text-xs text-muted-foreground">{detail}</p>}
      </div>
    </div>
  );
}

function Workspace({ row, admin }: { row: PersonRow; admin: boolean }) {
  const role = row.member?.role ?? row.invitation?.role;
  const waiting = Object.values(row.identities).find((i) => i.state === "waiting" && i.email);
  return (
    <div className="flex items-center gap-2">
      {row.member ? (
        <Badge variant={role === "org:admin" ? "secondary" : "outline"}>{role === "org:admin" ? "Workspace admin" : "Member"}</Badge>
      ) : row.invitation ? (
        <>
          <span className="text-muted-foreground" title={role === "org:admin" ? "Invited as workspace admin" : "Invited as member"}>
            Invited
          </span>
          {admin && <RevokeInvitation id={row.invitation.id} email={row.invitation.email} />}
        </>
      ) : (
        <>
          <span className="whitespace-nowrap text-muted-foreground">Not a member</span>
          {admin && waiting?.email && <Invite email={waiting.email} />}
        </>
      )}
    </div>
  );
}

/** Invites one person a repository already knows by email. */
function Invite({ email }: { email: string }) {
  const router = useRouter();
  const [refreshing, startTransition] = useTransition();
  const [state, setState] = useState<"idle" | "busy" | "error">("idle");
  return (
    <Button
      variant="ghost"
      size="sm"
      disabled={state === "busy" || refreshing}
      aria-label={`Invite ${email} to the workspace`}
      title={state === "error" ? "The invitation wasn't sent. Try again." : `Send an invitation to ${email}`}
      onClick={async () => {
        setState("busy");
        const r = await post("/api/org/invitations", { emails: [email], role: "org:member" });
        setState(r.ok ? "idle" : "error");
        if (r.ok) startTransition(() => router.refresh());
      }}
    >
      {state === "busy" || refreshing ? <Loader2 className="animate-spin" /> : <Send />}
      {state === "error" ? "Retry" : "Invite"}
    </Button>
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
