"use client";

import { useActionState, useState, useTransition } from "react";
import { Check, Copy, Loader2, Send, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Field, FormError, FormNotice } from "@/components/auth/ui";
import { approvePendingAccount, enrollClient, resendEnrollment, revokeClientEnrollment, type EnrollState, type RowResult } from "@/app/admin/actions";
import { NOTE_MAX } from "@/lib/enrollment";

function CopyLink({ link, label = "Copy link" }: { link: string; label?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <Button
      type="button"
      variant="ghost"
      size="sm"
      onClick={async () => {
        await navigator.clipboard.writeText(link);
        setCopied(true);
        setTimeout(() => setCopied(false), 2000);
      }}
    >
      {copied ? <Check /> : <Copy />}
      {copied ? "Copied" : label}
    </Button>
  );
}

export function EnrollForm() {
  const [state, action, pending] = useActionState<EnrollState, FormData>(enrollClient, { status: "idle" });
  return (
    // key: a successful enrollment clears the fields.
    <form action={action} key={state.status === "sent" ? state.link : "form"} className="space-y-4">
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="enroll-email" name="email" label="Client email" type="email" required autoComplete="off" placeholder="cto@acme.com" />
        <Field id="enroll-note" name="note" label="Note (optional, admins only)" maxLength={NOTE_MAX} autoComplete="off" placeholder="Acme, 40 engineers, intro by Sam" />
      </div>
      <FormError message={state.status === "error" ? state.error : null} />
      {state.status === "sent" && (
        <div role="status" className="flex flex-wrap items-center gap-2 rounded-lg border bg-muted px-3 py-2 text-sm">
          <span className="flex-1">
            {state.emailed ? `Invitation sent to ${state.email}.` : `Enrollment created for ${state.email}, but the email could not be sent. Share the link yourself.`}
          </span>
          <CopyLink link={state.link} />
        </div>
      )}
      <Button type="submit" disabled={pending}>
        {pending ? <Loader2 className="animate-spin" /> : <Send />}
        Send invitation
      </Button>
    </form>
  );
}

/** The accounts waiting for approval. An approved one leaves the table, so the result shows above it. */
export function PendingAccounts({ accounts }: { accounts: { id: string; email: string; name: string; signedUp: string }[] }) {
  const [busy, startTransition] = useTransition();
  const [approving, setApproving] = useState<string | null>(null);
  const [result, setResult] = useState<RowResult | null>(null);
  return (
    <div className="space-y-3">
      <FormError message={result && !result.ok ? result.error : null} />
      <FormNotice message={result?.ok ? (result.message ?? null) : null} />
      {accounts.length > 0 && (
        <div className="overflow-x-auto">
          <table className="w-full text-sm">
            <thead className="text-left text-xs text-muted-foreground">
              <tr className="border-b">
                <th className="py-2 pr-3 font-medium">Name</th>
                <th className="py-2 pr-3 font-medium">Email</th>
                <th className="py-2 pr-3 font-medium">Signed up</th>
                <th className="py-2 font-medium">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody className="divide-y">
              {accounts.map((a) => (
                <tr key={a.id} className="align-top">
                  <td className="py-2.5 pr-3 font-medium break-words">{a.name || "—"}</td>
                  <td className="py-2.5 pr-3 break-all">{a.email}</td>
                  <td className="py-2.5 pr-3 whitespace-nowrap text-muted-foreground">{a.signedUp}</td>
                  <td className="py-2.5 text-right">
                    <Button
                      size="sm"
                      disabled={busy}
                      aria-label={`Approve ${a.email}`}
                      onClick={() => {
                        setApproving(a.id);
                        startTransition(async () => setResult(await approvePendingAccount(a.email)));
                      }}
                    >
                      {busy && approving === a.id ? <Loader2 className="animate-spin" /> : <Check />}
                      Approve
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

export function EnrollmentActions({ id, email, link, canCopy, canRevoke }: { id: string; email: string; link: string; canCopy: boolean; canRevoke: boolean }) {
  const [busy, startTransition] = useTransition();
  const [result, setResult] = useState<RowResult | null>(null);
  const run = (fn: () => Promise<RowResult>) =>
    startTransition(async () => {
      setResult(await fn());
    });
  return (
    <span className="inline-flex flex-col items-end gap-1">
      <span className="inline-flex flex-wrap justify-end gap-1">
        {canCopy && <CopyLink link={link} />}
        <Button variant="ghost" size="sm" disabled={busy} aria-label={`Send the invitation to ${email} again`} onClick={() => run(() => resendEnrollment(id))}>
          <Send />
          Resend
        </Button>
        {canRevoke && (
          <Button variant="ghost" size="sm" disabled={busy} aria-label={`Revoke the enrollment of ${email}`} onClick={() => run(() => revokeClientEnrollment(id))}>
            {busy ? <Loader2 className="animate-spin" /> : <X />}
            Revoke
          </Button>
        )}
      </span>
      {result && <span className={result.ok ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>{result.ok ? result.message : result.error}</span>}
    </span>
  );
}
