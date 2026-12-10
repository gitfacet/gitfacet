"use client";

import { useEffect, useRef } from "react";
import { useRouter } from "next/navigation";
import { useOrganizationList } from "@clerk/nextjs";

/** Opened the URL of another of the user's workspaces: make it the active one, then reload the page. */
export function ActivateWorkspace({ orgId, name }: { orgId: string; name: string }) {
  const router = useRouter();
  const { isLoaded, setActive } = useOrganizationList();
  const started = useRef(false);

  useEffect(() => {
    if (!isLoaded || !setActive || started.current) return;
    started.current = true;
    void setActive({ organization: orgId }).then(() => router.refresh());
  }, [isLoaded, setActive, orgId, router]);

  return (
    <main className="mx-auto mt-[15vh] max-w-xl p-8 text-sm text-muted-foreground" aria-live="polite">
      Opening {name}…
    </main>
  );
}
