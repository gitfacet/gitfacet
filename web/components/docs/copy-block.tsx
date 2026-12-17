"use client";

import { useState } from "react";
import { Check, Copy } from "lucide-react";
import { Button } from "@/components/ui/button";

/** A multi-line block (code or prompt) with a copy button. */
export function CopyBlock({
  text,
  label = "Copy",
  maxHeight,
  wrap = false,
}: {
  text: string;
  label?: string;
  maxHeight?: string;
  wrap?: boolean;
}) {
  const [copied, setCopied] = useState(false);

  async function copy() {
    await navigator.clipboard.writeText(text).catch(() => undefined);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  }

  if (wrap) {
    return (
      <div className="overflow-hidden rounded-lg border bg-muted/40">
        <div className="flex items-center justify-between gap-2 border-b bg-muted/60 px-3 py-1.5">
          <span className="text-xs font-medium text-muted-foreground">Prompt</span>
          <Button variant="outline" size="sm" className="h-7 bg-background" onClick={copy}>
            {copied ? <Check /> : <Copy />}
            {copied ? "Copied" : label}
          </Button>
        </div>
        <pre
          className="overflow-auto px-4 py-3 font-mono text-xs leading-5 whitespace-pre-wrap break-words"
          style={maxHeight ? { maxHeight } : undefined}
        >
          {text}
        </pre>
      </div>
    );
  }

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
        onClick={copy}
      >
        {copied ? <Check /> : <Copy />}
        {copied ? "Copied" : label}
      </Button>
    </div>
  );
}
