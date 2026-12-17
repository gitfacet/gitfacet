"use client";

import { useState } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell, Divider, Field, FormError, FormNotice, GithubIcon, GoogleIcon } from "@/components/auth/ui";
import { SignedInNotice } from "@/components/auth/signed-in-notice";
import { authClient } from "@/lib/auth-client";
import type { SocialProviders } from "@/lib/social-providers";
import { authMessage, safeRedirect } from "@/lib/auth-redirect";
import { isInvitationRedirect } from "@/lib/request-access";
import { INVITE_ONLY_CODE, INVITE_ONLY_MESSAGE } from "@/lib/enrollment";

type Step = "password" | "code-email" | "code";

/**
 * After a sign-in, Better Auth may answer with a URL to follow: when gfct or an MCP client sent the
 * person here (OAuth authorization request), it is the way back to that client.
 */
export function follow(data: unknown, target: string) {
  const url = (data as { url?: unknown } | null)?.url;
  window.location.href = typeof url === "string" && url ? url : target;
}

export function SignInForm({ providers }: { providers: SocialProviders }) {
  const params = useSearchParams();
  const { data: session } = authClient.useSession();
  const origin = typeof window === "undefined" ? "http://localhost" : window.location.origin;
  const target = safeRedirect(params.get("redirect_url"), origin, "/");
  // Present when an OAuth client (gfct, MCP) sent the person here: no "already signed in" screen.
  const oauth = params.has("client_id") || params.has("sig");

  const [step, setStep] = useState<Step>("password");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState<null | "password" | "google" | "github" | "send" | "code">(null);
  // A Google or GitHub sign-in refused by the server comes back here with ?error=<code>.
  const [error, setError] = useState<string | null>(() => {
    const code = params.get("error");
    if (!code) return null;
    // Never echo error_description: anyone can put text in a link.
    return code === INVITE_ONLY_CODE ? INVITE_ONLY_MESSAGE : "Sign-in failed. Please try again.";
  });
  const [notice, setNotice] = useState<string | null>(null);
  const [finishing, setFinishing] = useState(false);

  async function run(kind: NonNullable<typeof busy>, fn: () => Promise<{ data: unknown; error: unknown }>, onOk: (data: unknown) => void) {
    setBusy(kind);
    setError(null);
    setNotice(null);
    const { data, error } = await fn();
    if (error) {
      setError(authMessage(error));
      setBusy(null);
      return;
    }
    onOk(data);
  }

  const done = (data: unknown) => {
    setFinishing(true);
    follow(data, target);
  };

  // Invite-only beta: account creation is offered only to people following an invitation link.
  const invited = isInvitationRedirect(params.get("redirect_url"));
  const signUpHref = invited ? `/sign-up?redirect_url=${encodeURIComponent(params.get("redirect_url")!)}` : "/request-access";

  if (session && !finishing && !oauth) return <SignedInNotice target={target} />;

  if (step === "code") {
    return (
      <AuthShell title="Check your email" subtitle={`We sent a sign-in code to ${email}.`}>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void run("code", () => authClient.signIn.emailOtp({ email: email.trim(), otp: code.trim() }), done);
          }}
          className="space-y-4"
        >
          <Field id="code" label="Sign-in code" inputMode="numeric" autoComplete="one-time-code" autoFocus required value={code} onChange={(e) => setCode(e.target.value)} />
          <FormError message={error} />
          <FormNotice message={notice} />
          <Button type="submit" size="lg" className="w-full" disabled={busy !== null || !code.trim()}>
            {busy === "code" && <Loader2 className="animate-spin" />}
            Continue
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="w-full"
            disabled={busy !== null}
            onClick={() =>
              void run("send", () => authClient.emailOtp.sendVerificationOtp({ email: email.trim(), type: "sign-in" }), () => {
                setBusy(null);
                setNotice(`We sent a new code to ${email.trim()}.`);
              })
            }
          >
            {busy === "send" && <Loader2 className="animate-spin" />}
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
          {invited ? "New to GitFacet?" : "No access yet?"}{" "}
          <Link href={signUpHref} className="font-medium text-foreground underline-offset-4 hover:underline">
            {invited ? "Create an account" : "Request access"}
          </Link>
        </>
      }
    >
      {/* Only providers registered by the server are rendered. */}
      {(providers.google || providers.github) && (
        <>
          {providers.google && <Button type="button" variant="outline" size="lg" className="w-full" disabled={busy !== null} onClick={() => void run("google", () => authClient.signIn.social({ provider: "google", callbackURL: new URL(target, origin).toString() }), (d) => follow(d, target))}>
            {busy === "google" ? <Loader2 className="animate-spin" /> : <GoogleIcon />} Continue with Google
          </Button>}
          {providers.github && <Button type="button" variant="outline" size="lg" className="w-full" disabled={busy !== null} onClick={() => void run("github", () => authClient.signIn.social({ provider: "github", callbackURL: new URL(target, origin).toString() }), (d) => follow(d, target))}>
            {busy === "github" ? <Loader2 className="animate-spin" /> : <GithubIcon />} Continue with GitHub
          </Button>}
          <Divider label="or" />
        </>
      )}
      {step === "password" ? (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void run("password", () => authClient.signIn.email({ email: email.trim(), password }), done);
          }}
          className="space-y-4"
        >
          <Field id="email" label="Email" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
          <Field id="password" label="Password" type="password" autoComplete="current-password" required value={password} onChange={(e) => setPassword(e.target.value)} />
          <FormError message={error} />
          <Button type="submit" size="lg" className="w-full" disabled={busy !== null}>
            {busy === "password" && <Loader2 className="animate-spin" />}
            Sign in
          </Button>
          <Button type="button" variant="ghost" size="sm" className="w-full" onClick={() => setStep("code-email")}>
            Email me a sign-in code instead
          </Button>
        </form>
      ) : (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void run("send", () => authClient.emailOtp.sendVerificationOtp({ email: email.trim(), type: "sign-in" }), () => {
              setBusy(null);
              setStep("code");
            });
          }}
          className="space-y-4"
        >
          <Field id="email" label="Email" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
          <FormError message={error} />
          <Button type="submit" size="lg" className="w-full" disabled={busy !== null}>
            {busy === "send" && <Loader2 className="animate-spin" />}
            Send me a code
          </Button>
          <Button type="button" variant="ghost" size="sm" className="w-full" onClick={() => setStep("password")}>
            Use my password instead
          </Button>
        </form>
      )}
    </AuthShell>
  );
}
