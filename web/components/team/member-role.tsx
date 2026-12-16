"use client";

import { Loader2 } from "lucide-react";
import { call, useAction } from "@/components/dashboard/actions";
import { RoleHint } from "./role-hint";

/** A workspace admin's control over another member's role. */
export function MemberRole({ userId, name, role }: { userId: string; name: string; role: string }) {
  const action = useAction();
  return (
    <span className="flex flex-col items-start gap-1">
      <span className="flex items-center gap-2">
        <RoleHint role={role}>
          <select
            aria-label={`Workspace role of ${name}`}
            value={role}
            disabled={action.busy}
            onChange={(e) => {
              const next = e.target.value;
              action.run(() => call(`/api/org/members/${encodeURIComponent(userId)}`, "PATCH", { role: next }));
            }}
            className="block h-7 rounded-lg border border-input bg-transparent px-2 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30"
          >
            <option value="org:member">Workspace member</option>
            <option value="org:admin">Workspace admin</option>
          </select>
        </RoleHint>
        {action.busy && <Loader2 className="size-4 animate-spin text-muted-foreground" />}
      </span>
      {action.error && <span className="text-xs text-destructive">{action.error}</span>}
    </span>
  );
}
