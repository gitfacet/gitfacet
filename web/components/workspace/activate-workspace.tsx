"use client";

import { useEffect, useRef } from "react";
import { useRouter } from "next/navigation";
import { authClient } from "@/lib/auth-client";

/** Opened the URL of another of the user's workspaces: make it the active one, then reload the page. */
export function ActivateWorkspace({ orgId, name }: { orgId: string; name: string }) {
  const router = useRouter();
  const started = useRef(false);

  useEffect(() => {
    if (started.current) return;
    started.current = true;
    void authClient.organization.setActive({ organizationId: orgId }).then(() => router.refresh());
  }, [orgId, router]);

  return (
    <main className="mx-auto mt-[15vh] max-w-xl p-8 text-sm text-muted-foreground" aria-live="polite">
      Opening {name}…
    </main>
  );
}
