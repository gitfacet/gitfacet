"use client";

import { useState } from "react";
import { useRouter } from "next/navigation";
import { ArrowRight, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Field, FormError } from "@/components/auth/ui";
import { authClient } from "@/lib/auth-client";
import { authMessage } from "@/lib/auth-redirect";

/** Organization slugs are unique: the name, then a random suffix. */
export function orgSlug(name: string): string {
  const base = name.toLowerCase().normalize("NFKD").replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40) || "workspace";
  return `${base}-${Math.random().toString(36).slice(2, 8)}`;
}

/**
 * Creates a workspace (an organization) and makes it active, or switches to one the user already
 * belongs to. Creating one needs a GitFacet enrollment (`canCreate`); the server checks it again.
 */
export function CreateWorkspace({ showExisting, canCreate }: { showExisting: boolean; canCreate: boolean }) {
  const router = useRouter();
  const { data: organizations } = authClient.useListOrganizations();
  const [name, setName] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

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
    try {
      const { data, error } = await authClient.organization.create({ name: name.trim(), slug: orgSlug(name) });
      if (error || !data) throw error;
      await activate(data.id);
      void fetch("/api/org/repos/provision", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ repoSlug: "workspace" }),
      }).catch(() => undefined);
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
            onChange={(e) => setName(e.target.value)}
          />
          <FormError message={error} />
          {/* Not held back while the list of existing workspaces loads: that list is only a shortcut. */}
          <Button type="submit" size="lg" disabled={busy !== null || name.trim().length < 2}>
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
