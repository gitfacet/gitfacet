"use client";

import { useEffect, useRef, useState } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { GitCommitHorizontal, Loader2 } from "lucide-react";
import { DiffFiles } from "@/components/diff-files";
import { Button } from "@/components/ui/button";
import type { CommitPreview } from "@/lib/commit-preview";
import type { FileDiff } from "@/lib/line-diff";

export type Commit = { commitSha: string; commitUrl?: string | null };

type DialogProps = {
  title: React.ReactNode;
  branch: string;
  /** What the commit changes; `null` while it isn't known. */
  preview: { files: FileDiff[]; message: string } | null;
  /** Replaces "One commit, n files". */
  summary?: string;
  /** The preview is for earlier input: a new one is on its way. */
  stale?: boolean;
  error: string | null;
  busy: boolean;
  destructive?: boolean;
  /** Small text next to the buttons. */
  note?: React.ReactNode;
  onCommit: () => void;
  onClose: () => void;
  /** Fields or explanations above the diff. */
  children?: React.ReactNode;
};

/**
 * The one pop-up through which the app writes to a repository: the commit message and the diff, then
 * a button that makes exactly that commit. `ReviewCommit` drives it for most changes.
 */
export function CommitDialog({ title, branch, preview, summary, stale = false, error, busy, destructive, note, onCommit, onClose, children }: DialogProps) {
  return (
    <Dialog.Root open onOpenChange={(open) => !open && !busy && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/40" />
        <Dialog.Popup className="fixed top-1/2 left-1/2 z-50 flex max-h-[calc(100dvh-2rem)] w-[calc(100vw-2rem)] max-w-2xl -translate-x-1/2 -translate-y-1/2 flex-col rounded-xl border bg-background text-sm shadow-lg outline-none">
          <div className="space-y-1 border-b p-4">
            <Dialog.Title className="text-base font-medium">{title}</Dialog.Title>
            <Dialog.Description className="text-muted-foreground">
              Review the changes, then commit them to <span className="font-mono">{branch}</span>. Nothing is written until you do.
            </Dialog.Description>
          </div>
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
            {children && (
              <fieldset disabled={busy} className="space-y-3 empty:hidden">
                {children}
              </fieldset>
            )}
            {preview ? (
              preview.files.length > 0 && (
                <div className={stale ? "space-y-3 opacity-50" : "space-y-3"}>
                  {preview.message && <pre className="rounded-lg border bg-muted/40 px-3 py-2 font-mono text-xs whitespace-pre-wrap">{preview.message}</pre>}
                  <DiffFiles files={preview.files} summary={summary} />
                </div>
              )
            ) : (
              !error && (
                <p className="flex items-center gap-2 text-muted-foreground">
                  <Loader2 className="size-4 animate-spin" /> Preparing the changes…
                </p>
              )
            )}
          </div>
          <div className="space-y-3 border-t p-4">
            {error && (
              <p role="alert" className="text-destructive">
                {error}
              </p>
            )}
            <div className="flex flex-wrap items-center justify-end gap-2">
              {note && <span className="mr-auto text-xs text-muted-foreground">{note}</span>}
              <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
                Cancel
              </Button>
              <Button variant={destructive ? "destructive" : "default"} size="sm" disabled={busy || stale || !preview?.files.length} onClick={onCommit}>
                {busy || (!preview && !error) ? <Loader2 className="animate-spin" /> : <GitCommitHorizontal />}
                {busy ? `Committing to ${branch}…` : `Commit to ${branch}`}
              </Button>
            </div>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

type Failed = { ok: false; error: string; message: string; data?: unknown };

async function send<T>(url: string, body: unknown): Promise<{ ok: true; data: T } | Failed> {
  try {
    const res = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    const data = (await res.json().catch(() => null)) as (T & { error?: string; message?: string }) | null;
    if (res.ok && data) return { ok: true, data };
    return { ok: false, error: data?.error ?? "unavailable", message: data?.message ?? "That didn't work. Please try again.", data };
  } catch {
    return { ok: false, error: "unavailable", message: "Couldn't reach the server. Check your connection." };
  }
}

type ReviewProps<P, C> = {
  title: React.ReactNode;
  /** Route that previews `body` with `preview: true`, and commits it with the digest of that preview. */
  url: string;
  body: Record<string, unknown>;
  destructive?: boolean;
  note?: React.ReactNode;
  children?: React.ReactNode;
  /** The diff in words. */
  explain?: (preview: P) => React.ReactNode;
  onClose: () => void;
  onCommitted: (commit: C) => void;
  /** Takes over a refusal, unless it returns `false`; the pop-up shows it otherwise. `data` is the whole answer. */
  onRefused?: (error: string, message: string, data?: unknown) => boolean | void;
};

/** Reviews then commits one change. The diff follows `body`; if the repository moved meanwhile, the new diff is shown and nothing is written. */
export function ReviewCommit<P extends CommitPreview = CommitPreview, C extends Commit = Commit>({ title, url, body, destructive, note, children, explain, onClose, onCommitted, onRefused }: ReviewProps<P, C>) {
  const key = JSON.stringify(body);
  const [shown, setShown] = useState<{ key: string; preview: P & { branch: string } } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [reload, setReload] = useState(0);
  const first = useRef(true);
  /** The error explains the new diff: it stays until the next change. */
  const keepError = useRef(false);

  useEffect(() => {
    let stale = false;
    const timer = window.setTimeout(
      async () => {
        first.current = false;
        const r = await send<P & { branch: string }>(url, { ...JSON.parse(key), preview: true });
        if (stale) return;
        if (r.ok) {
          setShown({ key, preview: r.data });
          if (!keepError.current) setError(null);
          keepError.current = false;
        } else if (!onRefused || onRefused(r.error, r.message, r.data) === false) setError(r.message);
      },
      first.current ? 0 : 350,
    );
    return () => {
      stale = true;
      window.clearTimeout(timer);
    };
    // `onRefused` is read when the answer arrives.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [url, key, reload]);

  async function commit() {
    if (shown?.key !== key) return;
    setBusy(true);
    setError(null);
    const r = await send<C>(url, { ...body, digest: shown.preview.digest });
    if (r.ok) return onCommitted(r.data);
    setBusy(false);
    if (r.error !== "changed" && onRefused && onRefused(r.error, r.message, r.data) !== false) return;
    setError(r.message);
    if (r.error === "changed") {
      keepError.current = true;
      setShown(null);
      setReload((n) => n + 1);
    }
  }

  return (
    <CommitDialog
      title={title}
      branch={shown?.preview.branch ?? "main"}
      preview={shown?.preview ?? null}
      stale={!!shown && shown.key !== key}
      error={error}
      busy={busy}
      destructive={destructive}
      note={note}
      onCommit={() => void commit()}
      onClose={onClose}
    >
      {children}
      {shown && explain?.(shown.preview)}
    </CommitDialog>
  );
}
