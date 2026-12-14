"use client";

import { useState } from "react";
import { Check, Copy } from "lucide-react";
import { Button } from "@/components/ui/button";

/** Copies a user ID, the `sub` of their tokens and of `.org/identities.yaml`. The ID itself shows on hover. */
export function CopyUserId({ id, name }: { id: string; name: string }) {
  const [state, setState] = useState<"idle" | "copied" | "error">("idle");
  async function copy() {
    try {
      await navigator.clipboard.writeText(id);
      setState("copied");
    } catch {
      setState("error");
    }
    setTimeout(() => setState("idle"), 2000);
  }
  return (
    <>
      <Button variant="ghost" size="icon" className="size-6 text-muted-foreground" onClick={copy} aria-label={`Copy the user ID of ${name}`} title={`Copy user ID: ${id}`}>
        {state === "copied" ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
      </Button>
      <span className="sr-only" aria-live="polite">
        {state === "copied" ? "User ID copied" : state === "error" ? "Copy failed" : ""}
      </span>
    </>
  );
}
