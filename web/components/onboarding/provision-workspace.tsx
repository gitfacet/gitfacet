"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { Loader2, RotateCw } from "lucide-react";
import { useRouter } from "next/navigation";
import { Button } from "@/components/ui/button";
import type { ProvisioningState } from "@/lib/store";

type Props = { workspaceSlug: string; repoSlug: string; initialState: ProvisioningState | "missing"; initialError: string | null };

export function ProvisionWorkspace({ workspaceSlug, repoSlug, initialState, initialError }: Props) {
  const router = useRouter();
  const [state, setState] = useState(initialState);
  const [error, setError] = useState(initialError);
  const [busy, setBusy] = useState(false);
  const [cooldownUntil, setCooldownUntil] = useState(0);
  const busyRef = useRef(false);
  const didAutoRun = useRef(false);

  const provision = useCallback(async () => {
    if (busyRef.current || Date.now() < cooldownUntil) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      const response = await fetch("/api/org/repos/provision", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ repoSlug }),
      });
      if (response.status === 503) {
        const seconds = Number(response.headers.get("Retry-After") ?? "5");
        const delay = Math.max(1, Number.isFinite(seconds) ? seconds : 5) * 1000;
        setCooldownUntil(Date.now() + delay);
      }
      const body = (await response.json().catch(() => null)) as {
        repo?: { provisioningState?: ProvisioningState; provisioningError?: string | null };
        error?: string;
      } | null;
      const nextState = body?.repo?.provisioningState;
      const nextError = body?.repo?.provisioningError ?? null;
      if (nextState) setState(nextState);
      setError(nextError);
      if (!response.ok) throw new Error(body?.error || "Repository setup is temporarily unavailable.");
      if (nextState === "ready") router.refresh();
    } catch (cause) {
      setState("failed");
      setError(cause instanceof Error ? cause.message : "Repository setup is temporarily unavailable.");
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }, [cooldownUntil, repoSlug, router]);

  useEffect(() => {
    if (didAutoRun.current || (initialState !== "missing" && initialState !== "provisioning")) return;
    didAutoRun.current = true;
    void provision();
  }, [initialState, provision]);

  useEffect(() => {
    if (cooldownUntil <= 0) return;
    const remaining = cooldownUntil - Date.now();
    if (remaining <= 0) {
      setCooldownUntil(0);
      return;
    }
    const timeout = window.setTimeout(() => setCooldownUntil(0), remaining);
    return () => window.clearTimeout(timeout);
  }, [cooldownUntil]);

  const pending = state === "missing" || state === "provisioning";
  return (
    <div className="space-y-3 rounded-lg border bg-muted/30 p-4" data-repo={repoSlug}>
      <p className="font-medium">{pending ? "Setting up your repository" : state === "failed" ? "Repository setup needs attention" : "Repository ready"}</p>
      <p className="text-sm text-muted-foreground">
        {pending ? "This usually takes a moment. You can continue and retry from here if needed." : state === "failed" ? error || "We couldn't finish repository setup." : "Your managed repository is ready to use."}
      </p>
      {error && state !== "failed" && <p className="text-sm text-destructive">{error}</p>}
      {state !== "ready" && <Button variant="outline" onClick={() => void provision()} disabled={busy || cooldownUntil > Date.now()}>{busy ? <Loader2 className="animate-spin" /> : <RotateCw />} Retry repository setup</Button>}
    </div>
  );
}
