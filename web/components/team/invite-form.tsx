"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Loader2, Send } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AddToRepos, RepoPicker, type RepoPick } from "./add-to-repos";
import type { PanelRepo } from "./identities-panel";

type Result = { sent: string[]; skipped: { email: string; reason: "member" | "pending" | "duplicate" }[] };

const REASONS: Record<string, string> = {
  member: "already a member",
  pending: "already invited",
  duplicate: "already invited",
};

const ERRORS: Record<string, string> = {
  not_admin: "Only admins can invite people.",
  bad_origin: "Request refused (unexpected origin).",
  no_email: "Enter at least one email address.",
  invalid_role: "Unknown role.",
  unavailable: "The invitation service isn't responding. Try again in a moment.",
};

/**
 * Invites people to the workspace and, in the same go, picks the repositories to add them to (those
 * the reader is an admin of), as admins or not. Each repository then takes one reviewed commit.
 */
export function InviteForm({ repos = [] }: { repos?: PanelRepo[] }) {
  const router = useRouter();
  const [, startTransition] = useTransition();
  const [emails, setEmails] = useState("");
  const [role, setRole] = useState("org:member");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<Result | null>(null);
  const [invited, setInvited] = useState<string[]>([]);
  const [picked, setPicked] = useState<RepoPick[]>([]);
  const [sentPicks, setSentPicks] = useState<RepoPick[]>([]);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    setResult(null);
    setInvited([]);
    try {
      const res = await fetch("/api/org/invitations", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ emails: [emails], role }),
      });
      const data = (await res.json().catch(() => ({}))) as Result & { error?: string; invalid?: string[]; max?: number };
      if (res.ok) {
        setResult(data);
        setInvited(data.sent);
        setSentPicks(picked);
        if (data.sent.length) setPicked([]);
        if (data.sent.length) setEmails("");
        startTransition(() => router.refresh());
      } else if (data.error === "invalid_email") {
        setError(`Invalid address${data.invalid!.length > 1 ? "es" : ""}: ${data.invalid!.join(", ")}`);
      } else if (data.error === "too_many") {
        setError(`You can send at most ${data.max} invitations at once.`);
      } else {
        setError(ERRORS[data.error ?? ""] ?? "Sending failed. Please try again.");
      }
    } catch {
      setError("Couldn't reach the server. Check your connection.");
    }
    setBusy(false);
  }

  return (
    <div className="space-y-3">
      <form onSubmit={submit} className="space-y-3">
        <div className="space-y-1.5">
          <label htmlFor="invite-emails" className="text-sm font-medium">
            Email addresses
          </label>
          <textarea
            id="invite-emails"
            value={emails}
            onChange={(e) => setEmails(e.target.value)}
            rows={3}
            placeholder={"alice@acme.io, bob@acme.io"}
            className="w-full resize-y rounded-lg border border-input bg-transparent px-3 py-2 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30"
          />
          <p className="text-xs text-muted-foreground">Separate addresses with commas or new lines.</p>
        </div>
        <fieldset hidden={invited.length > 0 && repos.length > 0} className="space-y-1.5">
          <legend className="text-sm font-medium">Add to repositories</legend>
          {repos.length > 0 ? (
            <>
              <p className="text-xs text-muted-foreground">Without a repository they can sign in, but see nothing. You review each commit after sending.</p>
              <RepoPicker repos={repos} picked={picked} onChange={setPicked} />
            </>
          ) : (
            <p className="text-xs text-muted-foreground">
              You aren&apos;t an admin of any repository here, so you can&apos;t add them to one. A repository admin can, in the Identities tab.
            </p>
          )}
        </fieldset>
        <div className="flex flex-wrap items-end gap-3">
          <div className="space-y-1.5">
            <label htmlFor="invite-role" className="text-sm font-medium">
              Role
            </label>
            <select
              id="invite-role"
              value={role}
              onChange={(e) => setRole(e.target.value)}
              className="block h-8 rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30"
            >
              <option value="org:member">Member: clones what their rights allow</option>
              <option value="org:admin">Admin: manages repositories and team</option>
            </select>
          </div>
          <Button type="submit" disabled={busy || !emails.trim()}>
            {busy ? <Loader2 className="animate-spin" /> : <Send />}
            Send invitations
          </Button>
        </div>
        <div aria-live="polite" className="space-y-1 text-sm">
          {error && <p className="text-destructive">{error}</p>}
          {result && result.sent.length > 0 && (
            <p className="text-emerald-700 dark:text-emerald-400">
              {result.sent.length === 1 ? "Invitation sent to " : `${result.sent.length} invitations sent: `}
              {result.sent.join(", ")}
            </p>
          )}
          {result && result.skipped.length > 0 && (
            <p className="text-muted-foreground">
              Skipped: {result.skipped.map((s) => `${s.email} (${REASONS[s.reason]})`).join(", ")}
            </p>
          )}
        </div>
      </form>
      {invited.length > 0 && repos.length > 0 && (
        <AddToRepos
          key={invited.join()}
          emails={invited}
          repos={repos}
          initial={sentPicks}
          onClose={() => setInvited([])}
        />
      )}
    </div>
  );
}
