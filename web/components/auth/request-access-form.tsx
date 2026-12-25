"use client";

import { useActionState, useState } from "react";
import Link from "next/link";
import { CheckCircle2, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell, Field, FormError } from "@/components/auth/ui";
import { requestAccess, type FormState } from "@/lib/public-form-client";
import { REASON_MAX } from "@/lib/request-access";

const SUBTITLE =
  "GitFacet is in beta: anyone can create an account, and we approve new workspaces as our capacity allows. Tell us about your team and we'll reach out.";

export function RequestAccessForm() {
  const [state, action, pending] = useActionState<FormState, FormData>(requestAccess, { status: "idle" });
  const [email, setEmail] = useState("");
  // The optional question opens once an email has been typed.
  const showReason = email.includes("@");

  const footer = (
    <>
      No account yet?{" "}
      <Link href="/sign-up" className="font-medium text-foreground underline-offset-4 hover:underline">
        Create one
      </Link>
      {" · "}Already have one?{" "}
      <Link href="/sign-in" className="font-medium text-foreground underline-offset-4 hover:underline">
        Sign in
      </Link>
    </>
  );

  if (state.status === "sent") {
    return (
      <AuthShell title="You're on the list" footer={footer}>
        <div className="flex flex-col items-center gap-3 text-center">
          <CheckCircle2 className="size-8 text-primary" aria-hidden />
          <p className="text-sm text-muted-foreground">Thanks for your interest in GitFacet. We'll email you as soon as we can open a workspace for your organization.</p>
          <Link href="/home" className="text-sm font-medium underline-offset-4 hover:underline">
            Back to the homepage
          </Link>
        </div>
      </AuthShell>
    );
  }

  return (
    <AuthShell title="Request access to GitFacet" subtitle={SUBTITLE} footer={footer}>
      <form action={action} className="space-y-4">
        <Field
          id="email"
          name="email"
          label="Work email"
          type="email"
          autoComplete="email"
          required
          autoFocus
          value={email}
          onChange={(e) => setEmail(e.target.value)}
        />
        {showReason && (
          <div className="space-y-1.5">
            <div className="flex items-baseline justify-between gap-2">
              <label htmlFor="reason" className="text-sm font-medium">
                Tell us why you are interested in GitFacet
              </label>
              <span className="text-xs text-muted-foreground">Optional</span>
            </div>
            <textarea
              id="reason"
              name="reason"
              defaultValue={state.status === "error" ? state.values.reason : undefined}
              rows={4}
              maxLength={REASON_MAX}
              className="w-full rounded-lg border border-input bg-transparent px-3 py-2 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30"
            />
          </div>
        )}
        {/* Honeypot for bots: hidden from people and assistive technology. */}
        <input type="text" name="website" tabIndex={-1} autoComplete="off" aria-hidden className="hidden" />
        <FormError message={state.status === "error" ? state.error : null} />
        <Button type="submit" size="lg" className="w-full" disabled={pending}>
          {pending && <Loader2 className="animate-spin" />}
          Request access
        </Button>
      </form>
    </AuthShell>
  );
}
