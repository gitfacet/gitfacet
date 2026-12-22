"use client";

import { useState } from "react";
import { DEFAULT_PROTECTED_PATH_PATTERNS, type MergeProtectionPolicy } from "@/lib/pulls";
import { Button } from "@/components/ui/button";

type Repo = { id: string; name: string; policy: MergeProtectionPolicy | null };
const defaults: MergeProtectionPolicy = {
  enabled: false,
  protectedPaths: [...DEFAULT_PROTECTED_PATH_PATTERNS],
  requireThirdPartyApproval: true,
  requireGreenCi: true,
};
const errors: Record<string, string> = {
  invalid_request: "Enter valid protected paths and policy settings.",
  not_admin: "Only workspace admins can manage merge protections.",
  bad_origin: "Request refused. Reload Workspace Settings and try again.",
  not_found: "That repository is no longer available.",
  merge_protection_invalid: "The saved merge protection settings are invalid.",
  unavailable: "Could not save these settings. Try again.",
};

export function PullProtectionForm({ initial }: { initial: Repo[] }) {
  const [repos, setRepos] = useState(initial);
  const [selected, setSelected] = useState(initial[0]?.id ?? "");
  const [policy, setPolicy] = useState<MergeProtectionPolicy>(initial[0]?.policy ?? defaults);
  const [paths, setPaths] = useState((initial[0]?.policy ?? defaults).protectedPaths.join("\n"));
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const current = repos.find((repo) => repo.id === selected);

  function choose(id: string) {
    const repo = repos.find((item) => item.id === id);
    if (!repo) return;
    const next = repo.policy ?? defaults;
    setSelected(id);
    setPolicy(next);
    setPaths(next.protectedPaths.join("\n"));
    setMessage("");
  }

  async function save(next: MergeProtectionPolicy) {
    setBusy(true);
    setMessage("");
    try {
      const response = await fetch("/api/org/workspace/pull-protection", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ repoId: selected, ...next }),
      });
      const data = await response.json();
      if (!response.ok) {
        setMessage(errors[data.error] ?? errors.unavailable);
        return;
      }
      const saved = data.policy as MergeProtectionPolicy;
      setPolicy(saved);
      setPaths(saved.protectedPaths.join("\n"));
      setRepos((items) => items.map((repo) => repo.id === selected ? { ...repo, policy: saved } : repo));
      setMessage("Merge protection settings saved.");
    } catch {
      setMessage(errors.unavailable);
    } finally {
      setBusy(false);
    }
  }

  async function reset() {
    setBusy(true);
    setMessage("");
    try {
      const response = await fetch("/api/org/workspace/pull-protection", {
        method: "DELETE",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ repoId: selected }),
      });
      const data = await response.json();
      if (!response.ok) {
        setMessage(errors[data.error] ?? errors.unavailable);
        return;
      }
      setPolicy(defaults);
      setPaths(defaults.protectedPaths.join("\n"));
      setRepos((items) => items.map((repo) => repo.id === selected ? { ...repo, policy: null } : repo));
      setMessage("Merge protection settings reset to defaults.");
    } catch {
      setMessage(errors.unavailable);
    } finally {
      setBusy(false);
    }
  }

  if (!repos.length) return <p className="text-sm text-muted-foreground">No repositories are connected to this workspace.</p>;
  return (
    <div className="space-y-4 text-sm">
      <label className="grid max-w-md gap-1.5">Repository
        <select className="h-9 rounded-lg border px-3" value={selected} disabled={busy} onChange={(event) => choose(event.target.value)}>
          {repos.map((repo) => <option key={repo.id} value={repo.id}>{repo.name}</option>)}
        </select>
      </label>
      <p className="text-muted-foreground">Protected-path merge checks are disabled by default for every repository.</p>
      <label className="flex items-center gap-2">
        <input type="checkbox" checked={policy.enabled} disabled={busy} onChange={(event) => setPolicy({ ...policy, enabled: event.target.checked })} />
        Require approval and green CI for protected paths
      </label>
      <label className="grid max-w-xl gap-1.5">Protected paths
        <textarea className="min-h-36 rounded-lg border px-3 py-2 font-mono text-xs" value={paths} disabled={busy}
          onChange={(event) => setPaths(event.target.value)} aria-label="Protected paths" />
      </label>
      <p className="text-muted-foreground">One glob per line. The default preset protects {DEFAULT_PROTECTED_PATH_PATTERNS.length} GitFacet policy paths.</p>
      <div className="space-y-2">
        <label className="flex items-center gap-2"><input type="checkbox" checked={policy.requireThirdPartyApproval} disabled={busy}
          onChange={(event) => setPolicy({ ...policy, requireThirdPartyApproval: event.target.checked })} /> Require approval from another reviewer</label>
        <label className="flex items-center gap-2"><input type="checkbox" checked={policy.requireGreenCi} disabled={busy}
          onChange={(event) => setPolicy({ ...policy, requireGreenCi: event.target.checked })} /> Require attested green CI</label>
      </div>
      <div className="flex items-center gap-3">
        <Button type="button" disabled={busy || !current} onClick={() => {
          const parsedPaths = paths.split("\n").map((path) => path.trim()).filter(Boolean);
          if (policy.enabled && parsedPaths.length === 0) {
            setMessage("Add at least one protected path pattern before enabling protection.");
            return;
          }
          void save({ ...policy, protectedPaths: parsedPaths });
        }}>Save protection</Button>
        <Button type="button" variant="outline" disabled={busy || !current} onClick={() => void reset()}>Reset to defaults</Button>
      </div>
      {message && <p role="status" className={message.endsWith("saved.") || message.endsWith("defaults.") ? "text-green-700" : "text-destructive"}>{message}</p>}
    </div>
  );
}
