"use client";

import type { ReactNode } from "react";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

type RoleKind = "owner" | "org:admin" | "org:member";

/** What each workspace role may do, in a few words. Files always depend on each repository's own rights. */
const ROLE_HINTS: Record<RoleKind, string> = {
  owner: "Created the workspace. Can do everything an admin can; this role can't be changed.",
  "org:admin": "Connects GitHub, chooses the repositories, invites people and changes roles. Files still depend on each repository's rights.",
  "org:member": "Signs in and reads what each repository's rights allow. Can't change the workspace, its repositories or its team.",
};

const roleKind = (role: string | undefined, owner?: boolean): RoleKind => (owner ? "owner" : role === "org:admin" ? "org:admin" : "org:member");

/**
 * Shows what a workspace role allows on hover or focus. `focusable` puts a plain badge in the tab order
 * so keyboard users reach the hint too; a picker inside is focusable on its own and needs no extra stop.
 */
export function RoleHint({ role, owner, focusable, children }: { role: string | undefined; owner?: boolean; focusable?: boolean; children: ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span
            tabIndex={focusable ? 0 : undefined}
            className="inline-flex cursor-default rounded-md outline-none focus-visible:ring-3 focus-visible:ring-ring/50"
          />
        }
      >
        {children}
      </TooltipTrigger>
      <TooltipContent>{ROLE_HINTS[roleKind(role, owner)]}</TooltipContent>
    </Tooltip>
  );
}
