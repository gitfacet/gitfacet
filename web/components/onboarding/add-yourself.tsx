"use client";

import { useEffect, useState } from "react";
import { useRouter } from "next/navigation";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AccessDialog, canReview, inspectAccess, type Bootstrap } from "./access-dialog";

type Props = {
  repoId: string;
  repoName: string;
  /** This page: GitHub sends the person back to it (allowed forms: `returnPath` in lib/github-access.ts). */
  from: string;
  /** Back from GitHub for this repository: open the diff, or show `error`. */
  resume: boolean;
  error: string | null;
  children: React.ReactNode;
};

/**
 * "Add yourself" next to `children`, for a workspace admin missing from a repository. Checks their own
 * GitHub access, then shows the commit as a diff, all from the page they are on.
 */
export function AddYourself({ repoId, repoName, from, resume, error, children }: Props) {
  const router = useRouter();
  const [loading, setLoading] = useState(false);
  const [access, setAccess] = useState<Bootstrap | null>(null);
  const [message, setMessage] = useState(resume ? error : null);

  async function start(returning: boolean) {
    setLoading(true);
    setMessage(null);
    const r = await inspectAccess(repoId);
    if ("message" in r) setMessage(r.message);
    else if (r.data.status === "ready") router.refresh();
    else if (canReview(r.data)) setAccess(r.data);
    else if (r.data.error) setMessage(r.data.error);
    else if (returning || r.data.githubLogin) setMessage("GitHub didn't confirm your access. Try again.");
    // Not checked yet: GitHub sends them back here, on the diff.
    else return window.location.assign(`/api/github/access?repo=${encodeURIComponent(repoId)}&from=${encodeURIComponent(from)}`);
    setLoading(false);
  }

  useEffect(() => {
    if (!resume) return;
    // A reload must not open the pop-up again. Deferred: Next.js only follows `replaceState` once its
    // own effects have run, and would bring the old address back on the next refresh otherwise.
    const timer = window.setTimeout(() => window.history.replaceState(null, "", from));
    if (!error) void start(true);
    return () => window.clearTimeout(timer);
    // Once, when coming back from GitHub.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
      {children}
      <Button size="sm" disabled={loading} onClick={() => void start(false)}>
        {loading && <Loader2 className="animate-spin" />}
        Add yourself
      </Button>
      {message && (
        <p role="alert" className="basis-full text-destructive">
          {message}
        </p>
      )}
      {access && (
        <AccessDialog
          repoId={repoId}
          repoName={repoName}
          initial={access}
          onClose={() => setAccess(null)}
          onCommitted={() => {
            setAccess(null);
            router.refresh();
          }}
          onRefused={(_, text) => {
            setAccess(null);
            setMessage(text);
          }}
        />
      )}
    </div>
  );
}
