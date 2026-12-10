"use client";

import { useRef, useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useSession, useSignIn } from "@clerk/nextjs";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell, Divider, Field, FormError, GoogleIcon } from "@/components/auth/ui";
import { SignedInNotice } from "@/components/auth/signed-in-notice";
import { clerkMessage, safeRedirect } from "@/lib/auth-redirect";

type Step = "credentials" | "code";

export function SignInForm() {
  const { signIn } = useSignIn();
  const { session } = useSession();
  const router = useRouter();
  const params = useSearchParams();
  const origin = typeof window === "undefined" ? "http://localhost" : window.location.origin;
  const target = safeRedirect(params.get("redirect_url"), origin, "/");

  const [step, setStep] = useState<Step>("credentials");
  const [identifier, setIdentifier] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState<null | "password" | "google" | "code">(null);
  const [error, setError] = useState<string | null>(null);

  // Set once our own sign-in activates the session, so the "already signed in" screen below
  // doesn't flash while we navigate away.
  const finishing = useRef(false);

  async function finish() {
    finishing.current = true;
    const { error } = await signIn.finalize({
      navigate: async ({ decorateUrl }) => {
        const url = decorateUrl(target);
        if (url.startsWith("http")) window.location.href = url;
        else router.push(url);
      },
    });
    if (error) {
      finishing.current = false;
      setError(clerkMessage(error));
    }
  }

  // After the first factor, either we're done or Clerk wants a one-time code
  // (second factor, or a new-device check).
  async function next() {
    if (signIn.status === "complete") return finish();
    if (signIn.status === "needs_second_factor" || signIn.status === "needs_client_trust") {
      const { error } = await signIn.mfa.sendEmailCode();
      if (error) return setError(clerkMessage(error));
      setStep("code");
      return;
    }
    setError("This account needs a verification step this page doesn't support yet. Try signing in with Google.");
  }

  async function submitPassword(e: React.FormEvent) {
    e.preventDefault();
    setBusy("password");
    setError(null);
    const { error } = await signIn.password({ identifier: identifier.trim(), password });
    if (error) setError(clerkMessage(error));
    else await next();
    setBusy(null);
  }

  async function submitCode(e: React.FormEvent) {
    e.preventDefault();
    setBusy("code");
    setError(null);
    const { error } = await signIn.mfa.verifyEmailCode({ code: code.trim() });
    if (error) setError(clerkMessage(error));
    else if (signIn.status === "complete") await finish();
    else setError("That code didn't complete sign-in. Request a new one and try again.");
    setBusy(null);
  }

  async function google() {
    setBusy("google");
    setError(null);
    const { error } = await signIn.sso({
      strategy: "oauth_google",
      redirectUrl: new URL(target, window.location.origin).toString(),
      redirectCallbackUrl: "/sso-callback",
    });
    if (error) {
      setError(clerkMessage(error));
      setBusy(null);
    }
  }

  const signUpHref = params.get("redirect_url") ? `/sign-up?redirect_url=${encodeURIComponent(params.get("redirect_url")!)}` : "/sign-up";

  // A session is already in this browser (possibly another account, or one Clerk still holds as
  // pending): offer to continue or sign out instead of a form Clerk would reject.
  if (session && !finishing.current) return <SignedInNotice target={target} />;

  if (step === "code") {
    return (
      <AuthShell title="Check your email" subtitle={`We sent a verification code to ${identifier}.`}>
        <form onSubmit={submitCode} className="space-y-4">
          <Field id="code" label="Verification code" inputMode="numeric" autoComplete="one-time-code" autoFocus required value={code} onChange={(e) => setCode(e.target.value)} />
          <FormError message={error} />
          <Button type="submit" size="lg" className="w-full" disabled={busy !== null || !code.trim()}>
            {busy === "code" && <Loader2 className="animate-spin" />}
            Continue
          </Button>
          <Button type="button" variant="ghost" size="sm" className="w-full" onClick={() => void signIn.mfa.sendEmailCode()}>
            Resend code
          </Button>
        </form>
      </AuthShell>
    );
  }

  return (
    <AuthShell
      title="Sign in to GitFacet"
      subtitle="Welcome back. Sign in to reach your team's repositories."
      footer={
        <>
          New to GitFacet?{" "}
          <Link href={signUpHref} className="font-medium text-foreground underline-offset-4 hover:underline">
            Create an account
          </Link>
        </>
      }
    >
      <Button type="button" variant="outline" size="lg" className="w-full" disabled={busy !== null} onClick={google}>
        {busy === "google" ? <Loader2 className="animate-spin" /> : <GoogleIcon />}
        Continue with Google
      </Button>
      <Divider label="or" />
      <form onSubmit={submitPassword} className="space-y-4">
        <Field id="identifier" label="Email" type="email" autoComplete="email" required value={identifier} onChange={(e) => setIdentifier(e.target.value)} />
        <Field id="password" label="Password" type="password" autoComplete="current-password" required value={password} onChange={(e) => setPassword(e.target.value)} />
        <FormError message={error} />
        <Button type="submit" size="lg" className="w-full" disabled={busy !== null}>
          {busy === "password" && <Loader2 className="animate-spin" />}
          Sign in
        </Button>
      </form>
    </AuthShell>
  );
}
