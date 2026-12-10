"use client";

import { useEffect, useRef } from "react";
import { useClerk } from "@clerk/nextjs";
import { Loader2 } from "lucide-react";

// Return point of "Continue with Google": Clerk finishes the OAuth exchange, activates the
// session and navigates to the destination chosen on the sign-in or sign-up page.
export default function SSOCallback() {
  const clerk = useClerk();
  const started = useRef(false);
  useEffect(() => {
    if (!clerk.loaded || started.current) return;
    started.current = true;
    void clerk.handleRedirectCallback({
      signInUrl: "/sign-in",
      signUpUrl: "/sign-up",
      signInFallbackRedirectUrl: "/",
      signUpFallbackRedirectUrl: "/onboarding",
    });
  }, [clerk, clerk.loaded]);
  return (
    <main className="flex min-h-svh items-center justify-center">
      <p className="flex items-center gap-2 text-sm text-muted-foreground">
        <Loader2 className="size-4 animate-spin" /> Signing you in…
      </p>
    </main>
  );
}
