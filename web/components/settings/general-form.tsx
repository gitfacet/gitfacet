"use client";

import { useState } from "react";
import { useRouter } from "next/navigation";
import { AlertTriangle, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { SLUG_MAX, slugProblem, workspaceSettingsPath, type SlugProblem } from "@/lib/workspace-paths";

const SLUG_PROBLEMS: Record<SlugProblem, string> = {
  too_short: "At least 2 characters.",
  too_long: `At most ${SLUG_MAX} characters.`,
  invalid_chars: "Use lowercase letters, digits and hyphens only.",
  bad_edges: "Can't start or end with a hyphen, or contain two in a row.",
  reserved: "This name is reserved. Pick another one.",
};

const ERRORS: Record<string, string> = {
  slug_taken: "Another workspace already uses this URL.",
  invalid_name: "Enter a name of at most 64 characters.",
  not_admin: "Only admins can change these settings.",
  bad_origin: "Request refused (unexpected origin).",
  unavailable: "The service isn't responding. Try again in a moment.",
};

const field =
  "h-9 w-full rounded-lg border border-input bg-transparent px-3 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-60 dark:bg-input/30";

export function GeneralSettingsForm({
  name: initialName,
  slug: initialSlug,
  admin,
  host,
  gateway,
}: {
  name: string;
  slug: string;
  admin: boolean;
  /** Host of the app's pages, shown before the slug. */
  host: string;
  /** Origin of the git gateway, for the clone URL preview. */
  gateway: string;
}) {
  const router = useRouter();
  const [name, setName] = useState(initialName);
  const [slug, setSlug] = useState(initialSlug);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const slugChanged = slug !== initialSlug;
  const problem = slugChanged ? slugProblem(slug) : null;
  const dirty = slugChanged || name.trim() !== initialName;

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (problem) return;
    setBusy(true);
    setError(null);
    setSaved(false);
    try {
      const res = await fetch("/api/org/workspace", {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name, slug }),
      });
      const data = (await res.json().catch(() => ({}))) as { workspace?: { slug: string; name: string }; error?: string; reason?: SlugProblem };
      if (res.ok && data.workspace) {
        setSaved(true);
        setName(data.workspace.name);
        // The page's own URL contains the slug: move to the new one.
        if (data.workspace.slug !== initialSlug) router.replace(workspaceSettingsPath(data.workspace.slug));
        router.refresh();
      } else if (data.error === "invalid_slug" && data.reason) {
        setError(SLUG_PROBLEMS[data.reason]);
      } else {
        setError(ERRORS[data.error ?? ""] ?? "Saving failed. Please try again.");
      }
    } catch {
      setError("Couldn't reach the server. Check your connection.");
    }
    setBusy(false);
  }

  return (
    <form onSubmit={submit} className="space-y-5">
      <div className="space-y-1.5">
        <label htmlFor="ws-name" className="text-sm font-medium">
          Name
        </label>
        <input id="ws-name" value={name} onChange={(e) => setName(e.target.value)} maxLength={64} disabled={!admin} className={field} />
      </div>

      <div className="space-y-1.5">
        <label htmlFor="ws-slug" className="text-sm font-medium">
          URL
        </label>
        <div className="flex items-stretch overflow-hidden rounded-lg border border-input focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50">
          <span className="flex items-center border-r bg-muted px-3 text-sm text-muted-foreground">
            {host}/
          </span>
          <input
            id="ws-slug"
            value={slug}
            onChange={(e) => setSlug(e.target.value.toLowerCase().replace(/\s+/g, "-"))}
            maxLength={SLUG_MAX}
            spellCheck={false}
            autoCapitalize="off"
            autoComplete="off"
            disabled={!admin}
            aria-invalid={problem ? true : undefined}
            aria-describedby="ws-slug-help"
            className="h-9 min-w-0 flex-1 bg-transparent px-3 font-mono text-sm outline-none disabled:opacity-60"
          />
        </div>
        <p id="ws-slug-help" className={problem ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
          {problem ? SLUG_PROBLEMS[problem] : "Lowercase letters, digits and hyphens. Also used in clone URLs."}
        </p>
        <p className="break-all font-mono text-xs text-muted-foreground">
          {gateway}/<span className="text-foreground">{slug || "…"}</span>/gh/&lt;owner&gt;/&lt;repo&gt;.git
        </p>
      </div>

      {slugChanged && !problem && (
        <div className="flex gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-sm">
          <AlertTriangle className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" />
          <div className="space-y-1">
            <p className="font-medium">Existing links and clones will stop working.</p>
            <p className="text-muted-foreground">
              Pages under <code className="font-mono">/{initialSlug}</code> won&apos;t redirect, and everyone with a clone must point it at the new
              URL:
            </p>
            <code className="block break-all font-mono text-xs">
              git remote set-url origin {gateway}/{slug}/gh/&lt;owner&gt;/&lt;repo&gt;.git
            </code>
          </div>
        </div>
      )}

      {admin && (
        <div className="flex items-center gap-3">
          <Button type="submit" disabled={busy || !dirty || !!problem || !name.trim()}>
            {busy && <Loader2 className="animate-spin" />}
            Save changes
          </Button>
          <p aria-live="polite" className="text-sm">
            {error && <span className="text-destructive">{error}</span>}
            {saved && !error && <span className="text-emerald-700 dark:text-emerald-400">Saved.</span>}
          </p>
        </div>
      )}
    </form>
  );
}
