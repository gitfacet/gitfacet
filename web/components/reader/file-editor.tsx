"use client";

import { useEffect, useState } from "react";
import { useRouter } from "next/navigation";
import { ReviewCommit } from "@/components/commit-dialog";
import { inputClass } from "@/components/team/identity-changes";
import { Button } from "@/components/ui/button";
import { hasConflictMarkers, MINE_LABEL, THEIRS_LABEL } from "@/lib/file-edit";
import type { FilePreview } from "@/lib/file-save";

type Props = {
  url: string;
  path: string;
  text: string;
  branch: string;
  /** The file's page, where the person lands after saving or cancelling. */
  doneHref: string;
};

const LEAVE = "Your changes to this file aren't saved. Leave anyway?";

/** Edits one file. "Save" shows the diff, then commits it; if someone else changed the same lines, both versions come back here. */
export function FileEditor({ url, path, text: opened, branch, doneHref }: Props) {
  const router = useRouter();
  /** The version of the branch the text started from. */
  const [base, setBase] = useState(opened);
  const [text, setText] = useState(opened);
  const [message, setMessage] = useState("");
  const [saving, setSaving] = useState(false);
  const [conflict, setConflict] = useState<{ mine: string } | null>(null);
  const [done, setDone] = useState(false);

  const dirty = !done && text !== base;
  const unresolved = !!conflict && hasConflictMarkers(text);
  const canSave = dirty && !unresolved;

  // Unsaved text is lost when the page goes away: ask first, for a reload and for a link of the app.
  useEffect(() => {
    if (!dirty) return;
    const unload = (e: BeforeUnloadEvent) => e.preventDefault();
    const click = (e: MouseEvent) => {
      const a = (e.target as Element | null)?.closest?.("a[href]");
      if (!a || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || a.getAttribute("target") === "_blank") return;
      if (window.confirm(LEAVE)) return;
      e.preventDefault();
      e.stopPropagation();
    };
    window.addEventListener("beforeunload", unload);
    document.addEventListener("click", click, true);
    return () => {
      window.removeEventListener("beforeunload", unload);
      document.removeEventListener("click", click, true);
    };
  }, [dirty]);

  function leave() {
    setDone(true);
    router.push(doneHref);
    router.refresh();
  }

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="min-w-0 font-mono text-sm break-all">{path}</h1>
        <div className="flex items-center gap-2">
          <Button variant="ghost" size="sm" onClick={() => (!dirty || window.confirm(LEAVE)) && leave()}>
            Cancel
          </Button>
          <Button size="sm" disabled={!canSave} onClick={() => setSaving(true)}>
            Save
          </Button>
        </div>
      </div>

      {conflict && (
        <div role="alert" className="space-y-3 rounded-md border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-sm">
          <p>
            <strong className="font-medium">Someone else changed the same lines while you were editing.</strong> Nothing was saved.{" "}
            {unresolved ? (
              <>
                Both versions are in the text: yours after <code className="font-mono text-xs">{`<<<<<<< ${MINE_LABEL}`}</code>, theirs before <code className="font-mono text-xs">{`>>>>>>> ${THEIRS_LABEL}`}</code>. Keep what you want, delete the marker lines, then save.
              </>
            ) : dirty ? (
              "Check the text, then save."
            ) : (
              "This is the latest version, without your changes."
            )}
          </p>
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" size="sm" onClick={() => setText(conflict.mine)}>
              Use my whole version
            </Button>
            <Button variant="outline" size="sm" onClick={() => setText(base)}>
              Use the latest version
            </Button>
          </div>
        </div>
      )}

      <textarea
        aria-label={`Contents of ${path}`}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
            e.preventDefault();
            if (canSave) setSaving(true);
          }
        }}
        spellCheck={false}
        autoFocus
        className="block min-h-[calc(100dvh-16rem)] w-full resize-y rounded-md border border-input bg-transparent p-4 font-mono text-[13px] leading-6 outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30"
      />

      {saving && (
        <ReviewCommit<FilePreview & { branch: string }>
          title={`Save ${path.split("/").at(-1)}`}
          url={url}
          body={{ path, baseText: base, text, message }}
          onClose={() => setSaving(false)}
          onCommitted={leave}
          onRefused={(error, _, data) => {
            if (error === "already_saved") return leave();
            const { current, merged } = (data ?? {}) as { current?: string; merged?: string };
            if (error !== "conflict" || current === undefined || merged === undefined) return false;
            setConflict({ mine: text });
            setBase(current);
            setText(merged);
            setSaving(false);
          }}
          explain={(p) => (
            <>
              {p.merged && (
                <p className="rounded-lg border bg-muted/40 px-3 py-2">Someone else also changed this file since you opened it, on other lines. Their changes are kept; below is what you add to them.</p>
              )}
              {p.files[0]?.lines.length === 0 && <p className="text-muted-foreground">Only the line break at the end of the file changes.</p>}
            </>
          )}
        >
          <label className="block space-y-1">
            <span className="text-xs text-muted-foreground">Commit message on {branch}</span>
            <input value={message} onChange={(e) => setMessage(e.target.value)} placeholder={`Update ${path}`} maxLength={2000} className={`${inputClass} w-full`} />
          </label>
        </ReviewCommit>
      )}
    </div>
  );
}
