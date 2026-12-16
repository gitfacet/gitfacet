"use client";

import { useState } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell, Divider, Field, FormError, FormNotice, GithubIcon, GoogleIcon } from "@/components/auth/ui";
import { SignedInNotice } from "@/components/auth/signed-in-notice";
import { follow } from "@/components/auth/sign-in-form";
import { authClient } from "@/lib/auth-client";
import type { SocialProviders } from "@/lib/social-providers";
import { authMessage, safeRedirect } from "@/lib/auth-redirect";

type Step = "details" | "code";

/**
 * Account creation. Email and password accounts confirm their address with a code before they get a
 * session: the gateway only trusts verified emails. An invitation link sends people here with
 * `redirect_url=/accept-invitation/<id>`.
 */
export function SignUpForm({ providers }: { providers: SocialProviders }) {
  const params = useSearchParams();
  const { data: session } = authClient.useSession();
  const origin = typeof window === "undefined" ? "http://localhost" : window.location.origin;
  // New accounts land on onboarding; invited people go back to their invitation.
  const target = safeRedirect(params.get("redirect_url"), origin, "/onboarding");

  const [step, setStep] = useState<Step>("details");
  const [firstName, setFirstName] = useState("");
  const [lastName, setLastName] = useState("");
  const [email, setEmail] = useState(params.get("email") ?? "");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState<null | "form" | "google" | "github" | "code" | "send">(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [finishing, setFinishing] = useState(false);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy("form");
    setError(null);
    const name = [firstName.trim(), lastName.trim()].filter(Boolean).join(" ") || email.trim().split("@")[0];
    const { error } = await authClient.signUp.email({ email: email.trim(), password, name, callbackURL: target });
    setBusy(null);
    if (error) return setError(authMessage(error));
    // The verification code went out with the sign-up (emailOTP.sendVerificationOnSignUp).
    setStep("code");
  }

  async function submitCode(e: React.FormEvent) {
    e.preventDefault();
    setBusy("code");
    setError(null);
    setNotice(null);
    const { data, error } = await authClient.emailOtp.verifyEmail({ email: email.trim(), otp: code.trim() });
    if (error) {
      setError(authMessage(error));
      setBusy(null);
      return;
    }
    setFinishing(true);
    follow(data, target);
  }

  if (session && !finishing) return <SignedInNotice target={target} />;

  if (step === "code") {
    return (
      // The server never says whether an address may sign up (invite-only beta): an address
      // without an invitation simply gets no code.
      <AuthShell title="Verify your email" subtitle={`Enter the code we sent to ${email}. No code? Use the address your invitation was sent to.`}>
        <form onSubmit={submitCode} className="space-y-4">
          <Field id="code" label="Verification code" inputMode="numeric" autoComplete="one-time-code" autoFocus required value={code} onChange={(e) => setCode(e.target.value)} />
          <FormError message={error} />
          <FormNotice message={notice} />
          <Button type="submit" size="lg" className="w-full" disabled={busy !== null || !code.trim()}>
            {busy === "code" && <Loader2 className="animate-spin" />}
            Verify and continue
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="w-full"
            disabled={busy !== null}
            onClick={async () => {
              setBusy("send");
              setError(null);
              setNotice(null);
              const { error } = await authClient.emailOtp.sendVerificationOtp({ email: email.trim(), type: "email-verification" });
              setBusy(null);
              if (error) setError(authMessage(error));
              else setNotice(`We sent a new code to ${email.trim()}.`);
            }}
          >
            {busy === "send" && <Loader2 className="animate-spin" />}
            Resend code
          </Button>
        </form>
      </AuthShell>
    );
  }

  const signInHref = params.get("redirect_url") ? `/sign-in?redirect_url=${encodeURIComponent(params.get("redirect_url")!)}` : "/sign-in";

  return (
    <AuthShell
      title="Create your GitFacet account"
      subtitle="Share filtered views of your GitHub repositories with your team."
      footer={
        <>
          Already have an account?{" "}
          <Link href={signInHref} className="font-medium text-foreground underline-offset-4 hover:underline">
            Sign in
          </Link>
        </>
      }
    >
      {/* Only providers registered by the server are rendered. */}
      {(providers.google || providers.github) && (
        <>
          {providers.google && <Button type="button" variant="outline" size="lg" className="w-full" disabled={busy !== null} onClick={async () => {
            setBusy("google"); setError(null);
            const { data, error } = await authClient.signIn.social({ provider: "google", callbackURL: new URL(target, origin).toString() });
            if (error) { setError(authMessage(error)); setBusy(null); } else follow(data, target);
          }}>
            {busy === "google" ? <Loader2 className="animate-spin" /> : <GoogleIcon />} Continue with Google
          </Button>}
          {providers.github && <Button type="button" variant="outline" size="lg" className="w-full" disabled={busy !== null} onClick={async () => {
            setBusy("github"); setError(null);
            const { data, error } = await authClient.signIn.social({ provider: "github", callbackURL: new URL(target, origin).toString() });
            if (error) { setError(authMessage(error)); setBusy(null); } else follow(data, target);
          }}>
            {busy === "github" ? <Loader2 className="animate-spin" /> : <GithubIcon />} Continue with GitHub
          </Button>}
          <Divider label="or" />
        </>
      )}
      <form onSubmit={submit} className="space-y-4">
        <div className="grid grid-cols-2 gap-3">
          <Field id="firstName" label="First name" autoComplete="given-name" value={firstName} onChange={(e) => setFirstName(e.target.value)} />
          <Field id="lastName" label="Last name" autoComplete="family-name" value={lastName} onChange={(e) => setLastName(e.target.value)} />
        </div>
        <Field id="email" label="Work email" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
        <Field id="password" label="Password" type="password" autoComplete="new-password" required minLength={10} value={password} onChange={(e) => setPassword(e.target.value)} />
        <FormError message={error} />
        <Button type="submit" size="lg" className="w-full" disabled={busy !== null}>
          {busy === "form" && <Loader2 className="animate-spin" />}
          Create account
        </Button>
      </form>
    </AuthShell>
  );
}
