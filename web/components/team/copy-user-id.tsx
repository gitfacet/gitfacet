"use client";

import { useState } from "react";
import { Check, Copy, Link2 } from "lucide-react";
import { Button } from "@/components/ui/button";

/**
 * Copies `value`. With `onHover`, it only shows while the pointer is over the closest `group/line`
 * (or while it has keyboard focus).
 */
export function CopyButton({ value, label, onHover = false }: { value: string; label: string; onHover?: boolean }) {
  const [state, setState] = useState<"idle" | "copied" | "error">("idle");
  async function copy() {
    try {
      await navigator.clipboard.writeText(value);
      setState("copied");
    } catch {
      setState("error");
    }
    setTimeout(() => setState("idle"), 2000);
  }
  const reveal = onHover && state === "idle" ? "opacity-0 group-hover/line:opacity-100 focus-visible:opacity-100" : "";
  return (
    <>
      <Button variant="ghost" size="icon" className={`size-5 shrink-0 text-muted-foreground ${reveal}`} onClick={copy} aria-label={label} title={label}>
        {state === "copied" ? <Check className="size-3" /> : <Copy className="size-3" />}
      </Button>
      <span className="sr-only" aria-live="polite">
        {state === "copied" ? "Copied" : state === "error" ? "Copy failed" : ""}
      </span>
    </>
  );
}

/** Copies a user ID, the `sub` of their tokens and of `.org/identities.yaml`. */
export function CopyUserId({ id, name }: { id: string; name: string }) {
  return <CopyButton value={id} label={`Copy the user ID of ${name}`} />;
}

/** Copies the link of a pending invitation, to pass on by hand. Only the invited email can use it. */
export function CopyInviteLink({ id, email }: { id: string; email: string }) {
  const [state, setState] = useState<"idle" | "copied" | "error">("idle");
  async function copy() {
    try {
      await navigator.clipboard.writeText(`${window.location.origin}/accept-invitation/${encodeURIComponent(id)}`);
      setState("copied");
    } catch {
      setState("error");
    }
    setTimeout(() => setState("idle"), 2000);
  }
  return (
    <Button variant="ghost" size="sm" onClick={copy} aria-label={`Copy the invitation link for ${email}`}>
      {state === "copied" ? <Check /> : <Link2 />}
      <span aria-live="polite">{state === "copied" ? "Copied" : state === "error" ? "Copy failed" : "Copy link"}</span>
    </Button>
  );
}
