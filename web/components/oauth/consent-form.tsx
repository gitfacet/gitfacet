"use client";

import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell, FormError } from "@/components/auth/ui";
import { authClient } from "@/lib/auth-client";
import { authMessage } from "@/lib/auth-redirect";

const SCOPE_TEXT: Record<string, string> = {
  "pulls:write": "Create, comment on, review, close and merge pull requests with your permissions",
  openid: "Know who you are",
  email: "See your email address",
  profile: "See your name and picture",
  offline_access: "Stay signed in until you revoke it",
};

/** An MCP client (or another registered app) asks to act for the signed-in person. */
export function ConsentForm({ clientName, scopes }: { clientName: string; scopes: string[] }) {
  const [busy, setBusy] = useState<null | "accept" | "deny">(null);
  const [error, setError] = useState<string | null>(null);

  async function decide(accept: boolean) {
    setBusy(accept ? "accept" : "deny");
    setError(null);
    const { data, error } = await authClient.oauth2.consent({ accept });
    if (error) {
      setError(authMessage(error));
      setBusy(null);
      return;
    }
    const url = (data as { url?: string; redirect_uri?: string } | null)?.url ?? (data as { redirect_uri?: string } | null)?.redirect_uri;
    if (url) window.location.href = url;
  }

  return (
    <AuthShell title={`Allow ${clientName}?`} subtitle={`${clientName} wants to use GitFacet as you. It only sees what your permissions allow.`}>
      <ul className="list-disc space-y-1 pl-5 text-sm">
        {scopes.map((s) => (
          <li key={s}>{SCOPE_TEXT[s] ?? s}</li>
        ))}
      </ul>
      <FormError message={error} />
      <div className="flex gap-2">
        <Button size="lg" className="flex-1" disabled={busy !== null} onClick={() => void decide(true)}>
          {busy === "accept" && <Loader2 className="animate-spin" />}
          Allow
        </Button>
        <Button size="lg" variant="outline" disabled={busy !== null} onClick={() => void decide(false)}>
          {busy === "deny" && <Loader2 className="animate-spin" />}
          Deny
        </Button>
      </div>
    </AuthShell>
  );
}
