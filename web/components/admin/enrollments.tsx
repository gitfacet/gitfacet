"use client";

import { useActionState, useState, useTransition } from "react";
import { Check, Copy, Loader2, Send, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Field, FormError } from "@/components/auth/ui";
import { enrollClient, resendEnrollment, revokeClientEnrollment, type EnrollState, type RowResult } from "@/app/admin/actions";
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
