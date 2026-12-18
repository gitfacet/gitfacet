"use client";

import { useEffect, useState } from "react";
import { Check, Copy } from "lucide-react";

type Props = {
  title: string;
  text: string;
  command?: boolean;
};

export function PromptBox({ title, text, command = false }: Props) {
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");

  useEffect(() => {
    if (status !== "copied") return;
    const timer = setTimeout(() => setStatus("idle"), 2200);
    return () => clearTimeout(timer);
  }, [status]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setStatus("copied");
    } catch {
      setStatus("failed");
    }
  }

  return (
    <figure className="gf-terminal guide-prompt">
      <figcaption>
        <span>{title}</span>
        <button type="button" onClick={copy} aria-live="polite">
          {status === "copied" ? <Check aria-hidden size={16} /> : <Copy aria-hidden size={16} />}
          {status === "copied" ? "Copied" : command ? "Copy command" : "Copy prompt"}
        </button>
      </figcaption>
      {status === "failed" && <p role="status">Clipboard unavailable. Select the text below and copy it manually.</p>}
      <pre tabIndex={0} aria-label={title}>
        <code>{text.split(/(\[[^\]\n]+\])/g).map((part, i) => i % 2 ? <mark key={i}>{part}</mark> : part)}</code>
      </pre>
    </figure>
  );
}
