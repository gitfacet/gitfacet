"use client";

import { useState } from "react";
import { Check, Copy } from "lucide-react";
import { Button } from "@/components/ui/button";

/** A multi-line block (code or prompt) with a copy button. */
export function CopyBlock({ text, label = "Copy", maxHeight }: { text: string; label?: string; maxHeight?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="relative">
      <pre
        className="overflow-auto rounded-lg border bg-muted px-4 py-3 font-mono text-xs leading-5 whitespace-pre"
        style={maxHeight ? { maxHeight } : undefined}
      >
        {text}
      </pre>
      <Button
        variant="outline"
        size="sm"
        className="absolute top-2 right-2 bg-background"
        onClick={async () => {
          await navigator.clipboard.writeText(text).catch(() => undefined);
          setCopied(true);
          setTimeout(() => setCopied(false), 2000);
        }}
      >
        {copied ? <Check /> : <Copy />}
        {copied ? "Copied" : label}
      </Button>
    </div>
  );
}
