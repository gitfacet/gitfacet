"use client";

import { useEffect, useRef, useState } from "react";
import { useRouter } from "next/navigation";
import { ArrowRight, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Field, FormError } from "@/components/auth/ui";
import { authClient } from "@/lib/auth-client";
import { authMessage } from "@/lib/auth-redirect";
import {
  MANAGED_REPO_SLUG_MAX,
  SLUG_MAX,
  managedRepoSlugProblem,
  slugProblem,
  suggestOrgHandle,
  type ManagedRepoSlugProblem,
  type SlugProblem,
} from "@/lib/workspace-paths";
import { normalizeOrgHandle } from "@/lib/org-handle";

/** Kept as a compatibility export for callers that used the old name. */
export function orgSlug(name: string): string {
  return suggestOrgHandle(name);
}

const SLUG_PROBLEMS: Record<SlugProblem, string> = {
  too_short: "Use at least 2 characters.",
  too_long: `Use at most ${SLUG_MAX} characters.`,
  invalid_chars: "Use lowercase letters, digits and hyphens only.",
  bad_edges: "Don't start or end with a hyphen, or use two hyphens in a row.",
  reserved: "This handle is reserved. Pick another one.",
};

const REPO_PROBLEMS: Record<ManagedRepoSlugProblem, string> = {
  empty: "Enter a repository name.",
  too_long: `Use at most ${MANAGED_REPO_SLUG_MAX} characters.`,
  invalid_chars: "Use lowercase letters, digits, dots, hyphens and underscores only.",
  bad_format: "Start with a letter or digit. Avoid '..' and a '.git' ending.",
  reserved: "This repository name is reserved. Pick another one.",
};

/**
 * Creates a workspace (an organization) and makes it active, or switches to one the user already
 * belongs to. Creating one needs a GitFacet enrollment (`canCreate`); the server checks it again.
 */
export function CreateWorkspace({ showExisting, canCreate, gateway }: { showExisting: boolean; canCreate: boolean; gateway: string }) {
  const router = useRouter();
  const { data: organizations } = authClient.useListOrganizations();
  const [name, setName] = useState("");
  const [handle, setHandle] = useState("");
  const [handleEdited, setHandleEdited] = useState(false);
  const [repoSlug, setRepoSlug] = useState("workspace");
  const [availability, setAvailability] = useState<"idle" | "checking" | "available" | "taken">("idle");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const availabilityRequest = useRef<AbortController | null>(null);

  const handleProblem = slugProblem(handle);
  const repoProblem = managedRepoSlugProblem(repoSlug);

  useEffect(() => {
    if (handleProblem) {
      availabilityRequest.current?.abort();
      setAvailability("idle");
      return;
    }
    const controller = new AbortController();
    availabilityRequest.current?.abort();
    availabilityRequest.current = controller;
    setAvailability("checking");
    const timer = setTimeout(() => {
      fetch(`/api/org/handle-available?slug=${encodeURIComponent(handle)}`, { signal: controller.signal })
        .then(async (res) => ({ ok: res.ok, body: (await res.json().catch(() => ({}))) as { available?: boolean } }))
        .then(({ ok, body }) => {
          if (!controller.signal.aborted) setAvailability(ok && body.available ? "available" : "taken");
        })
        .catch(() => {
          if (!controller.signal.aborted) setAvailability("idle");
        });
    }, 300);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [handle, handleProblem]);

  async function activate(id: string) {
    const { error } = await authClient.organization.setActive({ organizationId: id });
    if (error) throw error;
    router.replace("/onboarding");
    router.refresh();
  }

  async function create(e: React.FormEvent) {
    e.preventDefault();
    setBusy("create");
    setError(null);
    const cleanName = name.trim();
    const normalizedHandle = normalizeOrgHandle(handle);
    if (cleanName.length < 2 || cleanName.length > 64) {
      setError("Enter a workspace name between 2 and 64 characters.");
      setBusy(null);
      return;
    }
    if (normalizedHandle !== handle) setHandle(normalizedHandle);
    const normalizedHandleProblem = slugProblem(normalizedHandle);
    if (normalizedHandleProblem) {
      setError(SLUG_PROBLEMS[normalizedHandleProblem]);
      setBusy(null);
      return;
    }
    if (availability === "taken") {
      setError("That organization handle is already taken.");
      setBusy(null);
      return;
    }
    if (repoProblem) {
      setError(REPO_PROBLEMS[repoProblem]);
      setBusy(null);
      return;
    }
    try {
      const created = await authClient.organization.create({ name: cleanName, slug: normalizedHandle });
      if (created.error || !created.data) throw created.error ?? new Error("The workspace could not be created.");
      const active = await authClient.organization.setActive({ organizationId: created.data.id });
      if (active.error) throw active.error;
      await fetch("/api/org/repos/provision", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ repoSlug }),
      }).catch(() => undefined);
      router.replace("/onboarding");
      router.refresh();
    } catch (err) {
      setError(authMessage(err, "The workspace couldn't be created. Please try again."));
      setBusy(null);
    }
  }

  async function pick(id: string) {
    setBusy(id);
    setError(null);
    try {
      await activate(id);
    } catch (err) {
      setError(authMessage(err));
      setBusy(null);
    }
  }

  const existing = showExisting ? (organizations ?? []) : [];
  const handleFeedback = handleProblem
    ? SLUG_PROBLEMS[handleProblem]
    : availability === "checking"
      ? "Checking availability…"
      : availability === "available"
        ? "Available."
        : availability === "taken"
          ? "This handle is already taken."
          : "Lowercase letters, digits and hyphens.";

  return (
    <div className="space-y-6">
      {existing.length > 0 && (
        <div className="space-y-2">
          <p className="text-sm font-medium">Continue with a workspace you belong to</p>
          <ul className="divide-y rounded-lg border">
            {existing.map((o) => (
              <li key={o.id} className="flex items-center gap-3 px-3 py-2.5">
                <span className="min-w-0 flex-1 truncate text-sm">{o.name}</span>
                <Button size="sm" variant="outline" disabled={busy !== null} onClick={() => pick(o.id)}>
                  {busy === o.id && <Loader2 className="animate-spin" />}
                  Open
                </Button>
              </li>
            ))}
          </ul>
          {canCreate && <p className="pt-2 text-sm font-medium">Or create a new one</p>}
        </div>
      )}
      {canCreate && (
        <form onSubmit={create} className="space-y-4">
          <Field
            id="workspace-name"
            label="Workspace name"
            placeholder="Acme Engineering"
            autoComplete="organization"
            autoFocus={existing.length === 0}
            required
            maxLength={64}
            value={name}
            onChange={(e) => {
              const value = e.target.value;
              setName(value);
              if (!handleEdited) setHandle(suggestOrgHandle(value));
            }}
          />
          <div className="space-y-1.5">
            <label htmlFor="organization-handle" className="text-sm font-medium">Organization handle</label>
            <input
              id="organization-handle"
              value={handle}
              onChange={(e) => {
                setHandleEdited(true);
                setHandle(e.target.value.toLowerCase().replace(/\s+/g, "-"));
              }}
              maxLength={SLUG_MAX}
              spellCheck={false}
              autoCapitalize="off"
              autoComplete="off"
              required
              aria-invalid={handleProblem || availability === "taken" ? true : undefined}
              className="h-9 w-full rounded-lg border border-input bg-transparent px-3 font-mono text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50"
            />
            <p className={`text-xs ${handleProblem || availability === "taken" ? "text-destructive" : availability === "available" ? "text-emerald-700 dark:text-emerald-400" : "text-muted-foreground"}`} aria-live="polite">
              {handleFeedback}
            </p>
          </div>
          <div className="space-y-1.5">
            <label htmlFor="repository-name" className="text-sm font-medium">Repository name</label>
            <input
              id="repository-name"
              value={repoSlug}
              onChange={(e) => setRepoSlug(e.target.value.toLowerCase().replace(/\s+/g, "-"))}
              maxLength={MANAGED_REPO_SLUG_MAX}
              spellCheck={false}
              autoCapitalize="off"
              autoComplete="off"
              required
              aria-invalid={repoProblem ? true : undefined}
              className="h-9 w-full rounded-lg border border-input bg-transparent px-3 font-mono text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50"
            />
            <p className={repoProblem ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>{repoProblem ? REPO_PROBLEMS[repoProblem] : "Lowercase letters, digits, dots, hyphens and underscores."}</p>
          </div>
          <p className="break-all rounded-lg bg-muted px-3 py-2 font-mono text-xs text-muted-foreground">
            {gateway}/{handle || "your-org"}/{repoSlug || "workspace"}.git
            <span className="mt-1 block font-sans">GitFacet keeps the underlying storage repository private and opaque.</span>
          </p>
          <FormError message={error} />
          <Button type="submit" size="lg" disabled={busy !== null || cleanNameTooShort(name) || !!handleProblem || !!repoProblem || availability === "taken"}>
            {busy === "create" && <Loader2 className="animate-spin" />}
            {busy === "create" ? "Creating workspace…" : "Create workspace"}
            {busy !== "create" && <ArrowRight />}
          </Button>
        </form>
      )}
      {!canCreate && <FormError message={error} />}
    </div>
  );
}

function cleanNameTooShort(name: string): boolean {
  return name.trim().length < 2;
}
