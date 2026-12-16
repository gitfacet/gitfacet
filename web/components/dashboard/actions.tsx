"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Loader2, RefreshCw, Unlink } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export const MESSAGES: Record<string, string> = {
  not_admin: "Only workspace admins can do this.",
  bad_origin: "Request refused (unexpected origin).",
  not_found: "Not found. Reload the page.",
  invalid_role: "Unknown role.",
  own_role: "You can't change your own role. Ask another workspace admin.",
  owner: "Only the workspace owner can change the owner's role.",
  github_unavailable: "GitHub isn't responding. Try again in a moment.",
};

export async function call(url: string, method: string, body?: unknown): Promise<string | null> {
  try {
    const res = await fetch(url, {
      method,
      headers: body ? { "Content-Type": "application/json" } : undefined,
      body: body ? JSON.stringify(body) : undefined,
    });
    if (res.ok) return null;
    const data = (await res.json().catch(() => ({}))) as { error?: string };
    return MESSAGES[data.error ?? ""] ?? "That didn't work. Please try again.";
  } catch {
    return "Couldn't reach the server. Check your connection.";
  }
}

export function useAction() {
  const router = useRouter();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [, startTransition] = useTransition();
  async function run(fn: () => Promise<string | null>) {
    setBusy(true);
    setError(null);
    const err = await fn();
    setBusy(false);
    if (err) setError(err);
    else startTransition(() => router.refresh());
  }
  return { busy, error, run };
}

export function InstallationActions({ installationId, account }: { installationId: number; account: string }) {
  const sync = useAction();
  const detach = useAction();
  const [confirming, setConfirming] = useState(false);
  return (
    <div className="flex flex-col items-start gap-2 sm:items-end">
      <div className="flex flex-wrap gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={sync.busy}
          onClick={() => sync.run(() => call(`/api/org/installations/${installationId}/sync`, "POST"))}
        >
          {sync.busy ? <Loader2 className="animate-spin" /> : <RefreshCw />}
          Sync
        </Button>
        {!confirming ? (
          <Button variant="ghost" size="sm" onClick={() => setConfirming(true)}>
            <Unlink />
            Disconnect
          </Button>
        ) : (
          <span className="flex items-center gap-2 text-xs">
            <span>Disconnect {account}?</span>
            <Button
              variant="destructive"
              size="sm"
              disabled={detach.busy}
              onClick={() => detach.run(() => call(`/api/org/installations/${installationId}`, "DELETE"))}
            >
              {detach.busy && <Loader2 className="animate-spin" />}
              Confirm
            </Button>
            <Button variant="ghost" size="sm" onClick={() => setConfirming(false)}>
              Cancel
            </Button>
          </span>
        )}
      </div>
      {(sync.error || detach.error) && <p className="text-xs text-destructive">{sync.error ?? detach.error}</p>}
    </div>
  );
}

export function RepoToggle({ repoId, enabled, name }: { repoId: string; enabled: boolean; name: string }) {
  const action = useAction();
  const [value, setValue] = useState(enabled);
  return (
    <span className="flex flex-col items-end gap-1">
      <button
        type="button"
        role="switch"
        aria-checked={value}
        aria-label={`Serve ${name} through GitFacet`}
        disabled={action.busy}
        onClick={() => {
          const next = !value;
          setValue(next);
          void action.run(async () => {
            const err = await call(`/api/org/repos/${repoId}`, "PATCH", { enabled: next });
            if (err) setValue(!next);
            return err;
          });
        }}
        className={cn(
          "relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-60",
          value ? "border-primary bg-primary" : "border-input bg-muted",
        )}
      >
        <span
          className={cn(
            "inline-block size-4 rounded-full bg-background shadow transition-transform",
            value ? "translate-x-4" : "translate-x-0.5",
          )}
        />
      </button>
      {action.busy && (
        <span role="status" className="flex items-center gap-1 text-xs text-muted-foreground">
          <Loader2 className="size-3 animate-spin" />
          Saving…
        </span>
      )}
      {action.error && <span className="text-xs text-destructive">{action.error}</span>}
    </span>
  );
}

/** Re-reads an installation's repositories from GitHub (button only, no disconnect). */
export function SyncButton({ installationId, label = "Sync" }: { installationId: number; label?: string }) {
  const sync = useAction();
  return (
    <span className="inline-flex flex-col items-start gap-1">
      <Button
        variant="outline"
        size="sm"
        disabled={sync.busy}
        onClick={() => sync.run(() => call(`/api/org/installations/${installationId}/sync`, "POST"))}
      >
        {sync.busy ? <Loader2 className="animate-spin" /> : <RefreshCw />}
        {label}
      </Button>
      {sync.error && <span className="text-xs text-destructive">{sync.error}</span>}
    </span>
  );
}
