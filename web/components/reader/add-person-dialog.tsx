"use client";

import { useId, useState } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { ArrowRight, Loader2, Send } from "lucide-react";
import { inputClass } from "@/components/team/identity-changes";
import { inviteOne } from "@/components/team/invitations";
import { Button } from "@/components/ui/button";
import { matchEmail, type Candidate, type DirectoryPerson } from "@/lib/people";
import { isEmail } from "@/lib/team";

/** Someone about to be added to the repository; `invite` also invites them to the workspace once the commit is in. */
export type Addition = Candidate & { invite: boolean };

function Popup({ title, description, busy = false, onClose, children }: { title: React.ReactNode; description: React.ReactNode; busy?: boolean; onClose: () => void; children: React.ReactNode }) {
  return (
    <Dialog.Root open onOpenChange={(open) => !open && !busy && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/40" />
        <Dialog.Popup className="fixed top-1/2 left-1/2 z-50 w-[calc(100vw-2rem)] max-w-md -translate-x-1/2 -translate-y-1/2 space-y-4 rounded-xl border bg-background p-4 text-sm shadow-lg outline-none">
          <div className="space-y-1">
            <Dialog.Title className="text-base font-medium">{title}</Dialog.Title>
            <Dialog.Description className="text-muted-foreground">{description}</Dialog.Description>
          </div>
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** Confirms, then emails an invitation to someone the repository already lists by email. */
export function InviteDialog({ name, email, onClose, onInvited }: { name: string; email: string; onClose: () => void; onInvited: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function send() {
    setBusy(true);
    setError(null);
    const failed = await inviteOne(email);
    if (!failed) return onInvited();
    setError(failed);
    setBusy(false);
  }

  return (
    <Popup
      title={<>Invite {email} to GitFacet?</>}
      description={
        <>
          They get an email to join this workspace as a member. Once they sign in with this address, they can open everything <span className="font-mono">{name}</span> can in this repository.
        </>
      }
      busy={busy}
      onClose={onClose}
    >
      {error && (
        <p role="alert" className="text-destructive">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
          Cancel
        </Button>
        <Button size="sm" disabled={busy} onClick={() => void send()}>
          {busy ? <Loader2 className="animate-spin" /> : <Send />}
          Send invitation
        </Button>
      </div>
    </Popup>
  );
}

/** Asks for an email and says who it is in this workspace. The commit that adds them is reviewed next. */
export function AddPersonDialog({ people, candidates, inviter, onClose, onPick, onInvite }: {
  people: DirectoryPerson[];
  candidates: Candidate[];
  inviter: boolean;
  onClose: () => void;
  onPick: (who: Addition) => void;
  onInvite: (entry: { name: string; email: string }) => void;
}) {
  const [raw, setRaw] = useState("");
  const [invite, setInvite] = useState(true);
  const listId = useId();
  const email = raw.trim().toLowerCase();
  const match = isEmail(email) ? matchEmail(email, people, candidates) : null;
  const listed = match?.kind === "listed" ? match.person : null;
  const candidate = match?.kind === "candidate" ? match.candidate : null;

  return (
    <Popup title="Add a person to this repository" description="Enter their email. You review the commit before anything is written." onClose={onClose}>
      <form
        className="space-y-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (candidate) onPick({ ...candidate, invite: false });
          else if (match?.kind === "unknown") onPick({ key: email, name: email, email, invited: false, invite: inviter && invite });
        }}
      >
        <label className="block space-y-1">
          <span className="font-medium">Email</span>
          <input autoFocus required type="email" list={listId} autoComplete="off" value={raw} onChange={(e) => setRaw(e.target.value)} placeholder="name@company.com" className={`${inputClass} w-full`} />
          <datalist id={listId}>
            {candidates.map((c) => c.email && <option key={c.key} value={c.email}>{c.name}</option>)}
          </datalist>
        </label>
        <div aria-live="polite" className="space-y-2 empty:hidden">
          {listed && (
            <p>
              Already in this repository as <span className="font-mono">{listed.name}</span>
              {listed.state === "unlinked" ? ", without a GitFacet account." : "."}
            </p>
          )}
          {candidate && (
            <>
              <p>
                {candidate.invited ? (
                  "Already invited to this workspace. Their account is linked when you add them, and works once they sign in."
                ) : (
                  <>
                    <span className="font-medium">{candidate.name}</span> has a GitFacet account in this workspace. It&apos;s linked when you add them.
                  </>
                )}
              </p>
              {candidate.unverified && <p className="text-amber-700 dark:text-amber-400">This account never confirmed the address. Check with them before adding it.</p>}
            </>
          )}
          {match?.kind === "unknown" && (
            <>
              <p>No GitFacet account in this workspace.</p>
              {inviter ? (
                <label className="flex items-start gap-2">
                  <input type="checkbox" className="mt-1" checked={invite} onChange={(e) => setInvite(e.target.checked)} />
                  <span>
                    Also invite them to GitFacet
                    <span className="block text-xs text-muted-foreground">They get an email to join the workspace as a member, right after your commit.</span>
                  </span>
                </label>
              ) : (
                <p className="text-muted-foreground">You can add them now. They can sign in once a workspace admin invites them.</p>
              )}
            </>
          )}
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" size="sm" onClick={onClose}>
            Cancel
          </Button>
          {listed?.state === "unlinked" && inviter ? (
            <Button type="button" size="sm" onClick={() => onInvite({ name: listed.name, email })}>
              <Send />
              Invite to GitFacet
            </Button>
          ) : (
            <Button type="submit" size="sm" disabled={!candidate && match?.kind !== "unknown"}>
              Continue
              <ArrowRight />
            </Button>
          )}
        </div>
      </form>
    </Popup>
  );
}
