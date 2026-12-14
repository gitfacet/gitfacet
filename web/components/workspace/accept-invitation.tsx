"use client";

import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AuthShell, FormError } from "@/components/auth/ui";
import { authClient } from "@/lib/auth-client";
import { authMessage } from "@/lib/auth-redirect";

export function AcceptInvitation({ invitationId, organizationId, organizationName }: { invitationId: string; organizationId: string; organizationName: string }) {
  const [busy, setBusy] = useState<null | "accept" | "reject">(null);
  const [error, setError] = useState<string | null>(null);

  async function accept() {
    setBusy("accept");
    setError(null);
    const { error } = await authClient.organization.acceptInvitation({ invitationId });
    if (error) {
      setError(authMessage(error));
      setBusy(null);
      return;
    }
    await authClient.organization.setActive({ organizationId });
    window.location.href = "/";
  }

  async function reject() {
    setBusy("reject");
    setError(null);
    const { error } = await authClient.organization.rejectInvitation({ invitationId });
    if (error) {
      setError(authMessage(error));
      setBusy(null);
      return;
    }
    window.location.href = "/";
  }

  return (
    <AuthShell title={`Join ${organizationName}`} subtitle="You've been invited to this GitFacet workspace.">
      <FormError message={error} />
      <div className="flex gap-2">
        <Button size="lg" className="flex-1" disabled={busy !== null} onClick={() => void accept()}>
          {busy === "accept" && <Loader2 className="animate-spin" />}
          Join workspace
        </Button>
        <Button size="lg" variant="outline" disabled={busy !== null} onClick={() => void reject()}>
          {busy === "reject" && <Loader2 className="animate-spin" />}
          Decline
        </Button>
      </div>
    </AuthShell>
  );
}
