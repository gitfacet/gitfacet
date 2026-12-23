"use client";

import { useState, useTransition } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { Loader2, Plus, Send, UserPlus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AddToRepos, defaultAccess, describePicks, RepoPicker, type Invitee, type PanelRepo, type RepoPick } from "./add-to-repos";
import { inputClass } from "./identity-changes";

type Result = { sent: string[]; skipped: { email: string; reason: "member" | "pending" | "duplicate" }[] };
type Role = "org:member" | "org:admin";

/** One person to invite. From the second row on, `same` takes the access of the row above. */
type Row = { key: number; email: string; same: boolean; role: Role; picks: RepoPick[] };

const REASONS: Record<string, string> = {
  member: "already a member",
  pending: "already invited",
  duplicate: "already invited",
};

const ERRORS: Record<string, string> = {
  not_admin: "Only admins can add members.",
  bad_origin: "Request refused (unexpected origin).",
  no_email: "Enter at least one email address.",
  invalid_role: "Unknown role.",
  unavailable: "The invitation service isn't responding. Try again in a moment.",
};

const ROLES: Record<Role, string> = { "org:member": "Workspace member", "org:admin": "Workspace admin" };

const selectClass =
  "block h-8 rounded-lg border border-input bg-transparent px-2 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30";

let nextKey = 1;
const newRow = (same: boolean, picks: RepoPick[] = []): Row => ({ key: nextKey++, email: "", same, role: "org:member", picks });

/** The access a row ends up with: its own, or the one of the row above when `same`. */
function accessOf(rows: Row[], i: number): { role: Role; picks: RepoPick[] } {
  for (let j = i; j >= 0; j--) if (j === 0 || !rows[j].same) return { role: rows[j].role, picks: rows[j].picks };
  return { role: "org:member", picks: [] };
}

/**
 * Adds people to the workspace, with or without an invitation email, one row each: their workspace role, and the repositories to add
 * them to (those the reader is an admin of), with what they get on each root folder. A row can take the access of the row
 * above. Each repository then takes one reviewed commit. `preselect` starts with every repository picked, on a repository's
 * own page.
 */
export function InviteForm({ repos = [], preselect = false, linksHref }: {
  repos?: PanelRepo[];
  preselect?: boolean;
  /** The page listing invitation links, when it isn't this one. */
  linksHref?: string;
}) {
  const firstRow = () => newRow(false, preselect ? repos.map((r) => ({ id: r.id, access: defaultAccess(r) })) : []);
  const router = useRouter();
  const [, startTransition] = useTransition();
  const [rows, setRows] = useState<Row[]>(() => [firstRow()]);
  /** What is being sent: invitations with their email, or without. */
  const [busy, setBusy] = useState<null | "email" | "silent">(null);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<(Result & { notified: boolean }) | null>(null);
  const [invited, setInvited] = useState<Invitee[]>([]);

  const update = (key: number, change: Partial<Row>) => setRows((rs) => rs.map((r) => (r.key === key ? { ...r, ...change } : r)));
  const filled = rows.filter((r) => r.email.trim());

  /** Pasting several addresses into one row makes one row each, with the same access. */
  function paste(i: number, e: React.ClipboardEvent<HTMLInputElement>) {
    const emails = e.clipboardData.getData("text").split(/[\s,;]+/).filter(Boolean);
    if (emails.length < 2) return;
    e.preventDefault();
    setRows((rs) => [...rs.slice(0, i), { ...rs[i], email: emails[0] }, ...emails.slice(1).map((email) => ({ ...newRow(true), email })), ...rs.slice(i + 1)]);
  }

  async function submit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    // Enter in a field submits with the first submit button: the one that emails.
    const submitter = (e.nativeEvent as SubmitEvent).submitter as HTMLButtonElement | null;
    const notify = submitter?.value !== "silent";
    setBusy(notify ? "email" : "silent");
    setError(null);
    setResult(null);
    setInvited([]);
    const people = rows.map((r, i) => ({ email: r.email.trim(), ...accessOf(rows, i) })).filter((p) => p.email);
    const merged: Result = { sent: [], skipped: [] };
    try {
      // One request per workspace role.
      for (const role of Object.keys(ROLES) as Role[]) {
        const emails = people.filter((p) => p.role === role).map((p) => p.email);
        if (!emails.length) continue;
        const res = await fetch("/api/org/invitations", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ emails, role, notify }),
        });
        const data = (await res.json().catch(() => ({}))) as Result & { error?: string; invalid?: string[]; max?: number };
        if (!res.ok) {
          if (data.error === "invalid_email") setError(`Invalid address${data.invalid!.length > 1 ? "es" : ""}: ${data.invalid!.join(", ")}`);
          else if (data.error === "too_many") setError(`You can add at most ${data.max} people at once.`);
          else setError(ERRORS[data.error ?? ""] ?? (notify ? "Sending failed. Please try again." : "Adding failed. Please try again."));
          break;
        }
        merged.sent.push(...data.sent);
        merged.skipped.push(...data.skipped);
      }
    } catch {
      setError("Couldn't reach the server. Check your connection.");
    }
    if (merged.sent.length || merged.skipped.length) {
      setResult({ ...merged, notified: notify });
      const sent = new Set(merged.sent.map((s) => s.toLowerCase()));
      setInvited(people.filter((p) => sent.has(p.email.toLowerCase()) && p.picks.length > 0).map((p) => ({ email: p.email.toLowerCase(), picks: p.picks })));
      // Keep only the rows that weren't sent, to fix and send again.
      const left = rows.filter((r) => r.email.trim() && !sent.has(r.email.trim().toLowerCase()));
      setRows(left.length ? left.map((r, i) => (i === 0 ? { ...r, ...accessOf(rows, rows.indexOf(r)), same: false } : r)) : [firstRow()]);
      startTransition(() => router.refresh());
    }
    setBusy(null);
  }

  return (
    <div className="space-y-3">
      <form onSubmit={submit} className="space-y-3">
        <ul className="space-y-3">
          {rows.map((row, i) => (
            <li key={row.key} className="space-y-2 rounded-lg border p-3">
              <div className="flex flex-wrap items-center gap-2">
                <input
                  type="email"
                  aria-label={`Email address of person ${i + 1}`}
                  value={row.email}
                  onChange={(e) => update(row.key, { email: e.target.value })}
                  onPaste={(e) => paste(i, e)}
                  placeholder="name@company.com"
                  className={`${inputClass} min-w-0 flex-1 basis-56`}
                />
                {!(i > 0 && row.same) && (
                  <select aria-label={`Workspace role of person ${i + 1}`} value={row.role} onChange={(e) => update(row.key, { role: e.target.value as Role })} className={selectClass}>
                    <option value="org:member">Workspace member</option>
                    <option value="org:admin">Workspace admin</option>
                  </select>
                )}
                {rows.length > 1 && (
                  <Button type="button" variant="ghost" size="icon-sm" aria-label={`Remove person ${i + 1}`} onClick={() => setRows(rows.filter((r) => r.key !== row.key).map((r, j) => (j === 0 ? { ...r, same: false } : r)))}>
                    <X />
                  </Button>
                )}
              </div>
              {i > 0 && (
                <label className="flex flex-wrap items-center gap-x-2 text-xs">
                  <input
                    type="checkbox"
                    checked={row.same}
                    // Unticked: start from the access above, to change it from there.
                    onChange={(e) => update(row.key, e.target.checked ? { same: true } : { same: false, ...accessOf(rows, i - 1) })}
                  />
                  Same access as above
                  {row.same && (
                    <span className="text-muted-foreground">
                      : {ROLES[accessOf(rows, i).role]}
                      {repos.length > 0 && <span className="font-mono">, {describePicks(accessOf(rows, i).picks, repos)}</span>}
                    </span>
                  )}
                </label>
              )}
              {!(i > 0 && row.same) && repos.length > 0 && (
                <div className="space-y-1.5">
                  <p className="text-xs font-medium text-muted-foreground">Repository access:</p>
                  <RepoPicker repos={repos} picked={row.picks} onChange={(picks) => update(row.key, { picks })} />
                </div>
              )}
            </li>
          ))}
        </ul>
        {repos.length === 0 && (
          <p className="text-xs text-muted-foreground">
            You aren&apos;t an admin of the repository here, so you can&apos;t add them to it. A repository admin can, on its People &amp; service accounts page. Without access to the repository they can sign in, but see
            nothing.
          </p>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" variant="outline" size="sm" onClick={() => setRows([...rows, newRow(true)])}>
            <Plus />
            Add another person
          </Button>
          <Button type="submit" size="sm" disabled={busy !== null || filled.length === 0}>
            {busy === "email" ? <Loader2 className="animate-spin" /> : <Send />}
            {filled.length > 1 ? `Send ${filled.length} invitations` : "Send invitation"}
          </Button>
          <Button type="submit" value="silent" variant="outline" size="sm" disabled={busy !== null || filled.length === 0}>
            {busy === "silent" ? <Loader2 className="animate-spin" /> : <UserPlus />}
            Add without emailing
          </Button>
        </div>
        <p className="text-xs text-muted-foreground">Paste several addresses into one line to make a line each. If you add them to a repository, you review the commit next.</p>
        <div aria-live="polite" className="space-y-1 text-sm">
          {error && <p className="text-destructive">{error}</p>}
          {result && result.sent.length > 0 && (
            <p className="text-emerald-700 dark:text-emerald-400">
              {result.notified
                ? result.sent.length === 1
                  ? "Invitation sent to "
                  : `${result.sent.length} invitations sent: `
                : result.sent.length === 1
                  ? "Added without an email: "
                  : `${result.sent.length} people added without an email: `}
              {result.sent.join(", ")}
              {!result.notified && (
                <>
                  . To let them in, copy their invitation link from{" "}
                  {linksHref ? (
                    <Link href={linksHref} className="underline underline-offset-4">
                      Members
                    </Link>
                  ) : (
                    "the list below"
                  )}
                  . It works for 7 days.
                </>
              )}
            </p>
          )}
          {result && result.skipped.length > 0 && (
            <p className="text-muted-foreground">
              Skipped: {result.skipped.map((s) => `${s.email} (${REASONS[s.reason]})`).join(", ")}
            </p>
          )}
        </div>
      </form>
      {invited.length > 0 && repos.length > 0 && <AddToRepos key={invited.map((p) => p.email).join()} people={invited} repos={repos} onClose={() => setInvited([])} />}
    </div>
  );
}
