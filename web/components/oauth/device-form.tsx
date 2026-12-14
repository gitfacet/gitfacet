"use client";

import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell, Field, FormError } from "@/components/auth/ui";
import { authClient } from "@/lib/auth-client";
import { authMessage } from "@/lib/auth-redirect";

/** `gfct auth login --device`: the person confirms the code shown in their terminal. */
export function DeviceForm({ initialCode }: { initialCode: string }) {
  const [code, setCode] = useState(initialCode);
  const [busy, setBusy] = useState<null | "approve" | "deny">(null);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<null | "approved" | "denied">(null);

  async function decide(kind: "approve" | "deny") {
    setBusy(kind);
    setError(null);
    const userCode = code.trim().toUpperCase();
    const { error } = kind === "approve" ? await authClient.device.approve({ userCode }) : await authClient.device.deny({ userCode });
    setBusy(null);
    if (error) setError(authMessage(error, "That code is unknown or expired. Start again from your terminal."));
    else setDone(kind === "approve" ? "approved" : "denied");
  }

  if (done)
    return (
      <AuthShell
        title={done === "approved" ? "You're signed in" : "Sign-in refused"}
        subtitle={done === "approved" ? "Go back to your terminal: gfct finishes signing in." : "Nothing was signed in. You can close this page."}
      >
        <span />
      </AuthShell>
    );

  return (
    <AuthShell title="Sign in a device" subtitle="Check that this code matches the one in your terminal, then approve.">
      <form
        className="space-y-4"
        onSubmit={(e) => {
          e.preventDefault();
          void decide("approve");
        }}
      >
        <Field id="user-code" label="Code" autoComplete="off" autoFocus={!initialCode} required value={code} onChange={(e) => setCode(e.target.value)} />
        <FormError message={error} />
        <div className="flex gap-2">
          <Button type="submit" size="lg" className="flex-1" disabled={busy !== null || !code.trim()}>
            {busy === "approve" && <Loader2 className="animate-spin" />}
            Approve
          </Button>
          <Button type="button" variant="outline" size="lg" disabled={busy !== null || !code.trim()} onClick={() => void decide("deny")}>
            {busy === "deny" && <Loader2 className="animate-spin" />}
            Deny
          </Button>
        </div>
      </form>
    </AuthShell>
  );
}
