"use client";

import { useState } from "react";
import { Check, Copy } from "lucide-react";
import { Button } from "@/components/ui/button";

/** Une commande à copier, avec son bouton. */
export function CopyCommand({ command }: { command: string }) {
  const [state, setState] = useState<"idle" | "copied" | "error">("idle");
  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      setState("copied");
    } catch {
      setState("error");
    }
    setTimeout(() => setState("idle"), 2000);
  }
  return (
    <div className="flex items-stretch gap-2">
      <pre className="min-w-0 flex-1 overflow-x-auto rounded-md border bg-muted px-3 py-2 font-mono text-xs leading-5">{command}</pre>
      <Button variant="outline" size="icon" onClick={copy} aria-label={state === "copied" ? "Copié" : "Copier la commande"} title="Copier">
        {state === "copied" ? <Check /> : <Copy />}
      </Button>
      <span className="sr-only" aria-live="polite">
        {state === "copied" ? "Commande copiée" : state === "error" ? "Copie impossible" : ""}
      </span>
    </div>
  );
}
