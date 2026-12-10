"use client";

import { useEffect, useRef, useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useSession, useSignIn, useSignUp } from "@clerk/nextjs";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell, Divider, Field, FormError, GoogleIcon } from "@/components/auth/ui";
import { SignedInNotice } from "@/components/auth/signed-in-notice";
import { clerkMessage, safeRedirect } from "@/lib/auth-redirect";

type Step = "details" | "code";

/**
 * Account creation. Also handles the link from a team invitation e-mail:
 * `__clerk_ticket` + `__clerk_status` (`sign_up`: new account, `sign_in`: existing account).
 */
export function SignUpForm() {
  const { signUp } = useSignUp();
  const { signIn } = useSignIn();
  const { session } = useSession();
  const router = useRouter();
  const params = useSearchParams();
  const origin = typeof window === "undefined" ? "http://localhost" : window.location.origin;
  const ticket = params.get("__clerk_ticket");
  const ticketStatus = params.get("__clerk_status");
  // New accounts land on onboarding; invited people go straight to their team's dashboard.
  const target = safeRedirect(params.get("redirect_url"), origin, ticket ? "/" : "/onboarding");

  const [step, setStep] = useState<Step>("details");
  const [firstName, setFirstName] = useState("");
  const [lastName, setLastName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState<null | "form" | "google" | "code" | "ticket">(ticket && ticketStatus === "sign_in" ? "ticket" : null);
  const [error, setError] = useState<string | null>(null);

  const navigate = async ({ decorateUrl }: { decorateUrl: (url: string) => string }) => {
    const url = decorateUrl(target);
    if (url.startsWith("http")) window.location.href = url;
    else router.push(url);
  };

  // Set once our own sign-in activates the session, so the "already signed in" screen below
  // doesn't flash while we navigate away.
  const finishing = useRef(false);

  async function finish() {
    finishing.current = true;
    const { error } = await signUp.finalize({ navigate });
    if (error) {
      finishing.current = false;
      setError(clerkMessage(error));
    }
  }

  // An invitation for someone who already has an account: accept it by signing in with the ticket.
  const ticketTried = useRef(false);
  useEffect(() => {
    if (!ticket || ticketStatus !== "sign_in" || ticketTried.current) return;
    ticketTried.current = true;
    void (async () => {
      const { error } = await signIn.ticket({ ticket });
      if (error) {
        setError(clerkMessage(error));
        setBusy(null);
        return;
      }
      if (signIn.status === "complete") {
        const r = await signIn.finalize({ navigate });
        if (r.error) setError(clerkMessage(r.error));
      } else {
        router.replace(`/sign-in?redirect_url=${encodeURIComponent(target)}`);
      }
    })();
  }, [ticket, ticketStatus, signIn, router, target]); // eslint-disable-line react-hooks/exhaustive-deps

  async function afterCreate() {
    if (signUp.status === "complete") return finish();
    if (signUp.unverifiedFields.includes("email_address")) {
      const { error } = await signUp.verifications.sendEmailCode();
      if (error) return setError(clerkMessage(error));
      setStep("code");
      return;
    }
    setError(`Some details are still missing: ${signUp.missingFields.join(", ").replace(/_/g, " ") || "unknown"}.`);
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy("form");
    setError(null);
    const names = { firstName: firstName.trim() || undefined, lastName: lastName.trim() || undefined };
    if (ticket) {
      // Invitation for a new account: the e-mail is already verified by the ticket.
      const r = await signUp.ticket({ ticket, ...names });
      if (r.error) setError(clerkMessage(r.error));
      else if (signUp.status !== "complete") {
        const u = await signUp.update({ password });
        if (u.error) setError(clerkMessage(u.error));
        else await afterCreate();
      } else await finish();
    } else {
      const { error } = await signUp.password({ emailAddress: email.trim(), password, ...names });
      if (error) setError(clerkMessage(error));
      else await afterCreate();
    }
    setBusy(null);
  }

  async function submitCode(e: React.FormEvent) {
    e.preventDefault();
    setBusy("code");
    setError(null);
    const { error } = await signUp.verifications.verifyEmailCode({ code: code.trim() });
    if (error) setError(clerkMessage(error));
    else if (signUp.status === "complete") await finish();
    else setError(`Some details are still missing: ${signUp.missingFields.join(", ").replace(/_/g, " ")}.`);
    setBusy(null);
  }

  async function google() {
    setBusy("google");
    setError(null);
    const { error } = await signUp.sso({
      strategy: "oauth_google",
      redirectUrl: new URL(target, window.location.origin).toString(),
      redirectCallbackUrl: "/sso-callback",
    });
    if (error) {
      setError(clerkMessage(error));
      setBusy(null);
    }
  }

  if (busy === "ticket") {
    return (
      <AuthShell title="Joining your team…">
        <p className="flex items-center justify-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" /> Accepting your invitation
        </p>
      </AuthShell>
    );
  }

  // Already signed in and not accepting an invitation: continue or sign out, not a new account.
  if (session && !ticket && !finishing.current) return <SignedInNotice target={target} />;

  if (step === "code") {
    return (
      <AuthShell title="Verify your email" subtitle={`Enter the code we sent to ${email}.`}>
        <form onSubmit={submitCode} className="space-y-4">
          <Field id="code" label="Verification code" inputMode="numeric" autoComplete="one-time-code" autoFocus required value={code} onChange={(e) => setCode(e.target.value)} />
          <FormError message={error} />
          <Button type="submit" size="lg" className="w-full" disabled={busy !== null || !code.trim()}>
            {busy === "code" && <Loader2 className="animate-spin" />}
            Verify and continue
          </Button>
          <Button type="button" variant="ghost" size="sm" className="w-full" onClick={() => void signUp.verifications.sendEmailCode()}>
            Resend code
          </Button>
        </form>
      </AuthShell>
    );
  }

  const signInHref = params.get("redirect_url") ? `/sign-in?redirect_url=${encodeURIComponent(params.get("redirect_url")!)}` : "/sign-in";

  return (
    <AuthShell
      title={ticket ? "Join your team on GitFacet" : "Create your GitFacet account"}
      subtitle={ticket ? "You've been invited. Set up your account to get access." : "Share filtered views of your GitHub repositories with your team."}
      footer={
        !ticket && (
          <>
            Already have an account?{" "}
            <Link href={signInHref} className="font-medium text-foreground underline-offset-4 hover:underline">
              Sign in
            </Link>
          </>
        )
      }
    >
      {!ticket && (
        <>
          <Button type="button" variant="outline" size="lg" className="w-full" disabled={busy !== null} onClick={google}>
            {busy === "google" ? <Loader2 className="animate-spin" /> : <GoogleIcon />}
            Continue with Google
          </Button>
          <Divider label="or" />
        </>
      )}
      <form onSubmit={submit} className="space-y-4">
        <div className="grid grid-cols-2 gap-3">
          <Field id="firstName" label="First name" autoComplete="given-name" value={firstName} onChange={(e) => setFirstName(e.target.value)} />
          <Field id="lastName" label="Last name" autoComplete="family-name" value={lastName} onChange={(e) => setLastName(e.target.value)} />
        </div>
        {!ticket && <Field id="email" label="Work email" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />}
        <Field id="password" label="Password" type="password" autoComplete="new-password" required minLength={8} value={password} onChange={(e) => setPassword(e.target.value)} />
        {/* Clerk's bot protection renders its challenge here when it's enabled. */}
        <div id="clerk-captcha" />
        <FormError message={error} />
        <Button type="submit" size="lg" className="w-full" disabled={busy !== null}>
          {busy === "form" && <Loader2 className="animate-spin" />}
          {ticket ? "Join team" : "Create account"}
        </Button>
      </form>
    </AuthShell>
  );
}
