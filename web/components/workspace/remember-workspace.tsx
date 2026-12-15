"use client";

import { useEffect } from "react";
import { lastWorkspaceCookie } from "@/lib/last-workspace";

/** Remembers the active workspace on this device, so the next sign-in opens it again. */
export function RememberWorkspace({ orgId }: { orgId: string }) {
  useEffect(() => {
    document.cookie = lastWorkspaceCookie(orgId);
  }, [orgId]);
  return null;
}
