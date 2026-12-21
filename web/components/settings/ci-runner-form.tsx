"use client";

import { useState } from "react";
import { Button, buttonVariants } from "@/components/ui/button";
import type { CiInstallation } from "@/lib/ci-runner-settings";

const errors: Record<string, string> = {
  invalid_request: "Enter a GitHub organization login and a positive numeric installation ID.",
  invalid_installation: "Could not connect this installation. Check the organization, installation ID and workspace connection.",
  not_admin: "Only workspace admins can manage runners.",
  bad_origin: "Request refused. Reload Workspace Settings and try again.",
  unavailable: "Could not verify or save these settings. Try again.",
};

export function CiRunnerForm({ initial, installUrl, disabled, managed, oauth, connectionFailed }: {
  initial: CiInstallation | null;
  installUrl?: string;
  oauth: boolean;
  connectionFailed: boolean;
  disabled: boolean;
  managed: boolean;
}) {
  const [runner, setRunner] = useState(initial);
  const [org, setOrg] = useState(initial?.org ?? "");
  const [id, setId] = useState(initial?.installationId.toString() ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(connectionFailed ?
    "Connection failed. Sign in as a GitHub organization owner and check that the CI App has Members read access." : "");
  async function save(clear: boolean) {
    setBusy(true);
    setError("");
    try {
      const response = await fetch("/api/org/workspace/ci-runner", {
        method: clear ? "DELETE" : "PUT",
        headers: { "Content-Type": "application/json" },
        body: clear ? undefined : JSON.stringify({ org: org.trim(), installationId: Number(id) }),
      });
      const data = await response.json();
      if (!response.ok) return setError(errors[data.error] ?? errors.unavailable);
      setRunner(data.runner);
      setOrg(data.runner?.org ?? "");
      setId(data.runner?.installationId.toString() ?? "");
    } catch { setError(errors.unavailable); }
    finally { setBusy(false); }
  }

  return (
    <form className="space-y-4 text-sm" onSubmit={(event) => { event.preventDefault(); void save(false); }}>
      <p role="status">{runner ? `GitHub Actions for ${runner.org} (installation ${runner.installationId}).` :
        managed ? "Managed Fly Machines (default)" : "Managed Fly Machines (default) is unavailable on this server."}</p>
      <h3 className="font-medium">Bring Your Own GitHub Runner Organization (BYO)</h3>
      {disabled && <p>GitHub Actions is unavailable on this server.</p>}
      {oauth ? (
        <a className={buttonVariants({ variant: "outline" })} href="/api/github/ci/install">
          Connect GitHub runner organization
        </a>
      ) : installUrl && !disabled && <a className="inline-block underline" href={installUrl}>Install the GitFacet CI App</a>}
      <p className="text-muted-foreground">
        Manual entry works only for an organization already connected to this workspace through an active GitHub installation.
        {oauth && " For a separate runner organization, use the connection button above as a GitHub organization owner."}
      </p>
      <div className="grid gap-4 sm:grid-cols-2">
        <label className="grid gap-1.5">GitHub organization
          <input className="h-9 rounded-lg border px-3" required maxLength={39} disabled={disabled || busy}
            autoCapitalize="off" spellCheck={false} value={org} onChange={(e) => setOrg(e.target.value)} />
        </label>
        <label className="grid gap-1.5">Installation ID
          <input className="h-9 rounded-lg border px-3" required inputMode="numeric" pattern="[1-9][0-9]*" disabled={disabled || busy}
            value={id} onChange={(e) => setId(e.target.value)} />
        </label>
      </div>
      <p className="text-muted-foreground">Find the ID at the end of the App’s configuration URL in GitHub. Switching providers leaves existing secrets behind. Deposit them again on the new provider.</p>
      <div className="flex items-center gap-3">
        <Button type="submit" disabled={busy || disabled || (runner?.org === org && String(runner?.installationId) === id)}>Save runner</Button>
        {runner && <Button variant="outline" type="button" disabled={busy} onClick={() => void save(true)}>
          {managed ? "Use managed Fly Machines" : "Clear runner"}
        </Button>}
      </div>
      {error && <p role="alert" className="text-destructive">{error}</p>}
    </form>
  );
}
