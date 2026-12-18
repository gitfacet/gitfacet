"use client";

import { useState } from "react";

function PromptText({ prompt }: { prompt: string }) {
  return (
    <>
      {prompt.split(/(\[[A-Z0-9_]+\])/g).map((part, index) =>
        /^\[[A-Z0-9_]+\]$/.test(part) ? (
          <mark key={`${part}-${index}`} className="gf-prompt-placeholder">
            {part}
          </mark>
        ) : (
          <span key={index}>{part}</span>
        ),
      )}
    </>
  );
}

/** A keyboard-accessible prompt box with clipboard and old-browser selection fallback. */
export function AgentPromptBox({ prompt }: { prompt: string }) {
  const [copied, setCopied] = useState(false);

  async function copyPrompt() {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(prompt);
      } else {
        throw new Error("Clipboard API unavailable");
      }
    } catch {
      const textarea = document.createElement("textarea");
      textarea.value = prompt;
      textarea.setAttribute("readonly", "");
      textarea.style.position = "fixed";
      textarea.style.opacity = "0";
      document.body.appendChild(textarea);
      textarea.select();
      document.execCommand("copy");
      textarea.remove();
    }
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1800);
  }

  return (
    <div className="gf-prompt-box">
      <div className="gf-prompt-head">
        <span>Set up with agent</span>
        <button type="button" className="gf-prompt-copy" onClick={copyPrompt} aria-label="Copy setup prompt">
          {copied ? "Copied" : "Copy prompt"}
        </button>
      </div>
      <pre tabIndex={0} aria-label="Agent setup prompt">
        <code>
          <PromptText prompt={prompt} />
        </code>
      </pre>
    </div>
  );
}
