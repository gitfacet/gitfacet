"use client";

import { useState } from "react";
import {
  DEFAULT_MERGE_PROTECTION_POLICY,
  DEFAULT_PROTECTED_PATH_PATTERNS,
  hasProtectedPathWhenEnabled,
  MAX_REQUIRED_APPROVALS,
  MAX_REQUIRED_CHECKS,
  requiredChecksSchema,
  type MergeProtectionPolicy,
} from "@/lib/pulls";
import { Button } from "@/components/ui/button";

type Repo = { id: string; name: string; policy: MergeProtectionPolicy | null };
const defaults = DEFAULT_MERGE_PROTECTION_POLICY;
const checkName = requiredChecksSchema.element;
const errors: Record<string, string> = {
  invalid_request: "Enter valid protected paths, check names and policy settings.",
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
  const [checks, setChecks] = useState((initial[0]?.policy ?? defaults).requiredChecks.join("\n"));
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const current = repos.find((repo) => repo.id === selected);

  function show(next: MergeProtectionPolicy) {
    setPolicy(next);
    setPaths(next.protectedPaths.join("\n"));
    setChecks(next.requiredChecks.join("\n"));
  }

  function choose(id: string) {
    const repo = repos.find((item) => item.id === id);
    if (!repo) return;
    const next = repo.policy ?? defaults;
    setSelected(id);
    show(next);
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
      show(saved);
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
      show(defaults);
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
      <p className="text-muted-foreground">Merge rules are disabled by default for every repository.</p>
      <label className="flex items-center gap-2">
        <input type="checkbox" checked={policy.enabled} disabled={busy} onChange={(event) => setPolicy({ ...policy, enabled: event.target.checked })} />
        Enforce these rules when merging pull requests
      </label>
      <h3 className="font-medium">Every pull request</h3>
      <div className="space-y-2">
        <label className="flex items-center gap-2">
          <select className="h-9 rounded-lg border px-3" value={policy.requiredApprovals} disabled={busy}
            onChange={(event) => setPolicy({ ...policy, requiredApprovals: Number(event.target.value) })}>
            {Array.from({ length: MAX_REQUIRED_APPROVALS + 1 }, (_, n) => <option key={n} value={n}>{n}</option>)}
          </select>
          Required approvals from people other than the author, on the latest revision
        </label>
        <label className="flex items-center gap-2"><input type="checkbox" checked={policy.requireResolvedThreads} disabled={busy}
          onChange={(event) => setPolicy({ ...policy, requireResolvedThreads: event.target.checked })} /> Require every inline discussion to be resolved</label>
        <label className="flex items-center gap-2"><input type="checkbox" checked={policy.requirePullRequestOnDefaultBranch} disabled={busy}
          onChange={(event) => setPolicy({ ...policy, requirePullRequestOnDefaultBranch: event.target.checked })} /> Require a pull request for the default branch</label>
        {policy.requirePullRequestOnDefaultBranch && (
          <p className="text-muted-foreground">Recorded as policy only. Direct pushes to the default branch are not blocked yet.</p>
        )}
      </div>
      <label className="grid max-w-xl gap-1.5">Required checks
        <textarea className="min-h-20 rounded-lg border px-3 py-2 font-mono text-xs" value={checks} disabled={busy}
          onChange={(event) => setChecks(event.target.value)} />
      </label>
      <p className="text-muted-foreground">One check name per line, at most {MAX_REQUIRED_CHECKS}. The latest run of each must succeed on the latest revision.</p>
      <h3 className="font-medium">Changes to protected paths</h3>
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
          const requiredChecks = [...new Set(checks.split("\n").map((name) => name.trim()).filter(Boolean))];
          const invalid = requiredChecks.find((name) => !checkName.safeParse(name).success);
          if (invalid !== undefined || requiredChecks.length > MAX_REQUIRED_CHECKS) {
            setMessage(invalid === undefined ? `List at most ${MAX_REQUIRED_CHECKS} required checks.`
              : `"${invalid}" is not a valid check name. Use up to 64 letters, digits and . _ : / -`);
            return;
          }
          const next = { ...policy, protectedPaths: parsedPaths, requiredChecks };
          if (!hasProtectedPathWhenEnabled(next)) {
            setMessage("Add a protected path or another rule before enabling protection.");
            return;
          }
          void save(next);
        }}>Save protection</Button>
        <Button type="button" variant="outline" disabled={busy || !current} onClick={() => void reset()}>Reset to defaults</Button>
      </div>
      {message && <p role="status" className={message.endsWith("saved.") || message.endsWith("defaults.") ? "text-green-700" : "text-destructive"}>{message}</p>}
    </div>
  );
}
