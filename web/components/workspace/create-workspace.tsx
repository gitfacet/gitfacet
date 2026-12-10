"use client";

import { useState } from "react";
import { useRouter } from "next/navigation";
import { useOrganizationList } from "@clerk/nextjs";
import { ArrowRight, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Field, FormError } from "@/components/auth/ui";
import { clerkMessage } from "@/lib/auth-redirect";

/**
 * Creates a workspace (a Clerk organization) and makes it active, or switches to one the user
 * already belongs to.
 */
export function CreateWorkspace({ showExisting }: { showExisting: boolean }) {
  const router = useRouter();
  const { isLoaded, createOrganization, setActive, userMemberships } = useOrganizationList({ userMemberships: { infinite: true } });
  const [name, setName] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function activate(id: string) {
    await setActive!({ organization: id });
    router.replace("/onboarding");
    router.refresh();
  }

  async function create(e: React.FormEvent) {
    e.preventDefault();
    if (!createOrganization) return;
    setBusy("create");
    setError(null);
    try {
      const org = await createOrganization({ name: name.trim() });
      await activate(org.id);
    } catch (err) {
      setError(clerkMessage(err, "The workspace couldn't be created. Please try again."));
      setBusy(null);
    }
  }

  async function pick(id: string) {
    setBusy(id);
    setError(null);
    try {
      await activate(id);
    } catch (err) {
      setError(clerkMessage(err));
      setBusy(null);
    }
  }

  const existing = showExisting ? (userMemberships.data ?? []) : [];

  return (
    <div className="space-y-6">
      {existing.length > 0 && (
        <div className="space-y-2">
          <p className="text-sm font-medium">Continue with a workspace you belong to</p>
          <ul className="divide-y rounded-lg border">
            {existing.map((m) => (
              <li key={m.id} className="flex items-center gap-3 px-3 py-2.5">
                <span className="min-w-0 flex-1 truncate text-sm">{m.organization.name}</span>
                <span className="text-xs text-muted-foreground">{m.role === "org:admin" ? "Admin" : "Member"}</span>
                <Button size="sm" variant="outline" disabled={busy !== null} onClick={() => pick(m.organization.id)}>
                  {busy === m.organization.id && <Loader2 className="animate-spin" />}
                  Open
                </Button>
              </li>
            ))}
          </ul>
          <p className="pt-2 text-sm font-medium">Or create a new one</p>
        </div>
      )}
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
        <Button type="submit" size="lg" disabled={!isLoaded || busy !== null || name.trim().length < 2}>
          {busy === "create" ? <Loader2 className="animate-spin" /> : null}
          Create workspace
          <ArrowRight />
        </Button>
      </form>
    </div>
  );
}
