"use client";

import { Loader2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { call, useAction } from "@/components/dashboard/actions";

export function RevokeInvitation({ id, email }: { id: string; email: string }) {
  const action = useAction();
  return (
    <span className="flex flex-col items-end gap-1">
      <Button
        variant="ghost"
        size="sm"
        disabled={action.busy}
        aria-label={`Revoke the invitation for ${email}`}
        onClick={() => action.run(() => call(`/api/org/invitations/${encodeURIComponent(id)}`, "DELETE"))}
      >
        {action.busy ? <Loader2 className="animate-spin" /> : <X />}
        Revoke
      </Button>
      {action.error && <span className="text-xs text-destructive">{action.error}</span>}
    </span>
  );
}
