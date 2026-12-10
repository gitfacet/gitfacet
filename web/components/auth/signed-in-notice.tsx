"use client";

import { useState } from "react";
import { useClerk, useSession, useUser } from "@clerk/nextjs";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell } from "@/components/auth/ui";

/**
 * The browser still holds a Clerk session, but the server sent us to a sign-in or sign-up page.
 * That happens when the session is "pending" (a Clerk task is left, which the server counts as
 * signed out) or when it belongs to another account than the one the person wants. Without this
 * screen the form only fails with Clerk's "You're already signed in", and there is no way out.
 */
export function SignedInNotice({ target }: { target: string }) {
  const { session } = useSession();
  const { user } = useUser();
  const { signOut } = useClerk();
  const [busy, setBusy] = useState<null | "continue" | "signout">(null);
  if (!session) return null;

  const email = (user ?? session.user)?.primaryEmailAddress?.emailAddress;
  const active = session.status === "active";
  const here = `${window.location.pathname}${window.location.search}`;

  return (
    <AuthShell
      title="You're already signed in"
      subtitle={email ? `This browser is signed in as ${email}.` : "This browser already has a GitFacet session."}
    >
      {!active && (
        <p className="text-sm text-muted-foreground">
          This account can&apos;t open GitFacet yet. Sign out to use a different account.
        </p>
      )}
      {active && (
        <Button
          type="button"
          size="lg"
          className="w-full"
          disabled={busy !== null}
          onClick={() => {
            setBusy("continue");
            window.location.href = target;
          }}
        >
          {busy === "continue" && <Loader2 className="animate-spin" />}
          Continue{email ? ` as ${email}` : ""}
        </Button>
      )}
      <Button
        type="button"
        variant={active ? "outline" : "default"}
        size="lg"
        className="w-full"
        disabled={busy !== null}
        onClick={async () => {
          setBusy("signout");
          // Come back to this same page (and its redirect_url or invitation ticket) signed out.
          await signOut({ redirectUrl: here });
        }}
      >
        {busy === "signout" && <Loader2 className="animate-spin" />}
        Sign out and use another account
      </Button>
    </AuthShell>
  );
}
