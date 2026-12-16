"use client";

import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell } from "@/components/auth/ui";
import { authClient } from "@/lib/auth-client";
import { clearAccessMemory } from "@/lib/access-memory";

/**
 * The browser already holds a session on a sign-in or sign-up page (for example an invitation link
 * opened while signed in as someone else): continue as that account, or sign out and come back here.
 */
export function SignedInNotice({ target }: { target: string }) {
  const { data } = authClient.useSession();
  const [busy, setBusy] = useState<null | "continue" | "signout">(null);
  if (!data) return null;
  const email = data.user.email;

  return (
    <AuthShell title="You're already signed in" subtitle={`This browser is signed in as ${email}.`}>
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
        Continue as {email}
      </Button>
      <Button
        type="button"
        variant="outline"
        size="lg"
        className="w-full"
        disabled={busy !== null}
        onClick={async () => {
          setBusy("signout");
          clearAccessMemory();
          await authClient.signOut();
          // Same page (and its redirect or invitation), signed out.
          window.location.reload();
        }}
      >
        {busy === "signout" && <Loader2 className="animate-spin" />}
        Sign out and use another account
      </Button>
    </AuthShell>
  );
}
