"use client";

import { useEffect, useState } from "react";
import { useRouter } from "next/navigation";
import { Check, GitBranch, Globe, Loader2, Lock, UserPlus } from "lucide-react";
import { RepoToggle } from "@/components/dashboard/actions";
import { Button, buttonVariants } from "@/components/ui/button";
import { AccessDialog, canReview, inspectAccess, type Bootstrap } from "./access-dialog";

type Repo = { id: string; githubRepo: string; defaultBranch: string; private: boolean; enabled: boolean };

const STATUS: Record<string, string> = {
  empty_repo: "This repository is empty. Add yourself to get started.",
  needs_bootstrap: "Nobody is set up in this repository yet. Add yourself to get started.",
  needs_member: "You aren't in this repository's directory yet.",
};

const accessKey = (repoId: string) => `gitfacet:access:${repoId}`;

/** Member name the person last had access as, in this tab (`sessionStorage` may be unavailable). */
function recall(repoId: string): string | null {
  try {
    return window.sessionStorage.getItem(accessKey(repoId));
  } catch {
    return null;
  }
}

function remember(repoId: string, memberName: string | null) {
  try {
    if (memberName) window.sessionStorage.setItem(accessKey(repoId), memberName);
    else window.sessionStorage.removeItem(accessKey(repoId));
  } catch {}
}

const checkUrl = (repoId: string) => `/api/github/access?repo=${encodeURIComponent(repoId)}`;

/** One repository of the onboarding list: served or not, and the signed-in person's own access to it. */
export function RepoRow({ repo, openSetup }: { repo: Repo; openSetup: boolean }) {
  const router = useRouter();
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [access, setAccess] = useState<Bootstrap | null>(null);
  const [reviewing, setReviewing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  /**
   * Reads the person's access, then goes straight to the diff when there is one to commit. On a
   * click, a missing GitHub check is made on the way: GitHub sends the person back here, on the diff.
   */
  async function load(review: boolean, verify = false) {
    setLoading(true);
    const r = await inspectAccess(repo.id);
    if (verify && "data" in r && STATUS[r.data.status] && !r.data.githubLogin) return window.location.assign(checkUrl(repo.id));
    setOpen(true);
    setLoading(false);
    if ("message" in r) return setError(r.message);
    setAccess(r.data);
    if (review && canReview(r.data)) setReviewing(true);
  }

  // Back from GitHub, or sent here from the repository's page.
  useEffect(() => {
    if (openSetup && repo.enabled) void load(true);
    // Only for the link that was followed, not on every refresh of the list.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openSetup]);

  // After a reload, the row still says the person has access: remembered for this tab when last
  // checked, rather than one GitHub inspection per repository on every visit. A click re-checks.
  const [remembered, setRemembered] = useState<string | null>(null);
  useEffect(() => setRemembered(recall(repo.id)), [repo.id]);
  useEffect(() => {
    if (access) remember(repo.id, access.status === "ready" ? access.memberName : null);
  }, [repo.id, access]);
  const readyAs = access ? (access.status === "ready" ? access.memberName : null) : remembered;

  return (
    <li className="px-3 py-2.5">
      <div className="flex flex-wrap items-center gap-3">
        <div className="min-w-0 flex-1">
          <p className="truncate font-mono text-sm font-medium">{repo.githubRepo}</p>
          <p className="mt-0.5 flex items-center gap-3 text-xs text-muted-foreground">
            <span className="inline-flex items-center gap-1">
              {repo.private ? <Lock className="size-3" /> : <Globe className="size-3" />}
              {repo.private ? "Private" : "Public"}
            </span>
            <span className="inline-flex items-center gap-1">
              <GitBranch className="size-3" />
              {repo.defaultBranch}
            </span>
            {repo.enabled && readyAs && (
              <span className="inline-flex items-center gap-1 text-emerald-700 dark:text-emerald-400">
                <Check className="size-3" />
                You have access as <span className="font-mono">{readyAs}</span>
              </span>
            )}
          </p>
        </div>
        {repo.enabled && (
          <Button
            variant="outline"
            size="sm"
            disabled={loading}
            aria-expanded={open}
            onClick={() => {
              setError(null);
              if (open) setOpen(false);
              else void load(true, true);
            }}
          >
            {loading ? <Loader2 className="animate-spin" /> : <UserPlus />}
            {readyAs ? "Your access" : "Set up your access"}
          </Button>
        )}
        <RepoToggle repoId={repo.id} enabled={repo.enabled} name={repo.githubRepo} />
      </div>

      {repo.enabled && open && (access || error) && (
        <div className="mt-3 space-y-3 rounded-lg border bg-muted/30 p-3 text-sm">
          {error && (
            <p role="alert" className="text-destructive">
              {error}
            </p>
          )}
          {access && <Access repo={repo} access={access} onReview={() => setReviewing(true)} />}
        </div>
      )}

      {reviewing && access && (
        <AccessDialog
          repoId={repo.id}
          repoName={repo.githubRepo}
          initial={access}
          onClose={() => setReviewing(false)}
          onCommitted={() => {
            setReviewing(false);
            setError(null);
            void load(false);
            router.refresh();
          }}
          onRefused={(_, message) => {
            setReviewing(false);
            setError(message);
            void load(false);
          }}
        />
      )}
    </li>
  );
}

function Access({ repo, access, onReview }: { repo: Repo; access: Bootstrap; onReview: () => void }) {
  if (access.status === "ready")
    return (
      <p className="flex items-center gap-2">
        <Check className="size-4 text-emerald-600" />
        <span>
          You have access as <span className="font-mono">{access.memberName}</span>.
        </span>
      </p>
    );
  const invalid = access.status === "invalid_directory";
  return (
    <>
      <p>{invalid ? (access.error ?? "This repository's directory can't be read. Fix it in Git first.") : STATUS[access.status]}</p>
      {!invalid && access.githubLogin && access.error && <p className="text-destructive">{access.error}</p>}
      {!invalid && !access.githubLogin && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="max-w-sm text-xs text-muted-foreground">GitFacet first checks on GitHub that your own account can write to this repository.</p>
          <a href={checkUrl(repo.id)} className={buttonVariants({ size: "sm" })}>
            Verify my GitHub access
          </a>
        </div>
      )}
      {canReview(access) && (
        <Button size="sm" onClick={onReview}>
          Review changes
        </Button>
      )}
    </>
  );
}
