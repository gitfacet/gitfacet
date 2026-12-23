"use client";
import { useState } from "react";
import Link from "next/link";
import { GitPullRequest, ArrowRight, ArrowLeft, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { diffLines } from "@/lib/pull-diff";
import type { Patch } from "@/lib/pull-store";

type Summary = {
  number: number;
  source: string;
  target: string;
  state: string;
  title: string;
  opener: string;
  revision: string;
  draft: boolean;
};
type Anchor = { path: string; side: "new" | "old"; line: number };
export type PullList = { items: Summary[]; total: number; before: number | null };
type Feedback = {
  id: string;
  author: string;
  opinion: string | null;
  body: string;
  outdated: boolean;
  parent_comment_id: string | null;
  resolved_at: string | null;
  resolved_by: string | null;
} & Partial<Anchor>;
export type PullDetail = Summary & {
  description: string;
  writable: boolean;
  files: Patch;
  feedback: Feedback[];
  reviewers: { reviewer: string }[];
  checks: { name: string; state: string; conclusion: string | null }[];
};
type Props = {
  root: string;
  main: string;
  name: string;
  api: string;
  list?: PullList;
  query?: string;
  state?: string;
  /** `author`, `reviewer` and `draft`, as sent to the API. */
  filters?: Record<string, string>;
  branches?: string[];
  detail?: PullDetail;
  /** The opener or a writer of every affected path. */
  canManage?: boolean;
};
const errors: Record<string, string> = {
  merge_refused: "The merge was refused. Check for conflicts or try rebase for changes with different readers.",
  draft_pr: "This pull request is a draft. Mark it as ready before merging.",
  protected_path_approval_required:
    "This change touches protected paths. It needs an approval from someone else and no pending change request.",
  protected_path_ci_required: "This change touches protected paths. Every check must pass on this revision first.",
  required_approvals_missing: "This repository requires more approvals on the current revision.",
  changes_requested: "A reviewer requested changes on this revision. They must approve before the merge.",
  unresolved_threads: "Resolve every inline discussion before merging, including outdated ones.",
  required_checks_missing: "A required check has not passed on the current revision.",
  merge_protection_invalid: "The merge rules of this repository are invalid. Ask a workspace admin to review them.",
  reviewer_unavailable: "This person cannot review the request. Reviewers must be workspace members who can read all of it.",
  limit_exceeded: "The limit is reached. Remove or close something first.",
  slow_down: "Too many changes in a short time. Wait a minute and try again.",
  forbidden: "You do not have permission to do this.",
};
const field = "rounded-lg border bg-background px-3 py-2 text-sm";
const panel = "rounded-xl border bg-card p-5 space-y-4";
function Branches({ pr }: { pr: Summary }) {
  return (
    <span className="inline-flex items-center gap-2 font-mono text-xs text-muted-foreground">
      <span>{pr.source}</span>
      <ArrowRight size={14} />
      {pr.target}
    </span>
  );
}
function DraftBadge() {
  return <span className="rounded-full border border-dashed px-3 py-1 text-xs text-muted-foreground">Draft</span>;
}
function Thread({
  root,
  replies,
  open,
  manage,
  busy,
  submit,
}: {
  root: Feedback;
  replies: Feedback[];
  open?: boolean;
  manage?: boolean;
  busy: boolean;
  submit: (action: string, body: Record<string, unknown>) => Promise<void>;
}) {
  const [replying, setReplying] = useState(false);
  const comment = root.opinion === null;
  const resolved = root.resolved_at !== null;
  return (
    <article className="space-y-2 border-t pt-3">
      <p className="text-sm font-medium">
        {root.author} {root.opinion?.replaceAll("_", " ")} {root.outdated && " · Outdated"}
        {resolved && ` · Resolved by ${root.resolved_by}`}
      </p>
      {root.path && (
        <code className="text-xs">
          {root.path} · {root.side} line {root.line}
        </code>
      )}
      <p className="whitespace-pre-wrap break-words">{root.body}</p>
      {replies.map((reply) => (
        <div key={reply.id} className="ml-4 space-y-1 border-l pl-4">
          <p className="text-sm font-medium">{reply.author}</p>
          <p className="whitespace-pre-wrap break-words">{reply.body}</p>
        </div>
      ))}
      {open && comment && (
        <div className="flex flex-wrap gap-2">
          {!replying && (
            <Button variant="outline" size="sm" onClick={() => setReplying(true)}>
              Reply
            </Button>
          )}
          {manage && root.path && (
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => void submit(`comments/${root.id}/${resolved ? "unresolve" : "resolve"}`, {})}
            >
              {resolved ? "Reopen thread" : "Resolve thread"}
            </Button>
          )}
        </div>
      )}
      {open && replying && (
        <form
          className="grid gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            void submit("comments", { body: new FormData(e.currentTarget).get("body"), parent_comment_id: root.id });
          }}
        >
          <textarea required name="body" aria-label="Reply" maxLength={32768} className={field} />
          <div className="flex gap-2">
            <Button type="submit" size="sm" disabled={busy}>
              Send reply
            </Button>
            <Button type="button" variant="outline" size="sm" onClick={() => setReplying(false)}>
              Cancel
            </Button>
          </div>
        </form>
      )}
    </article>
  );
}
function PersonFilter({ name, any, me, value = "" }: { name: string; any: string; me: string; value?: string }) {
  return (
    <select name={name} aria-label={any} defaultValue={value} className={field}>
      <option value="">{any}</option>
      <option value="@me">{me}</option>
      {value && value !== "@me" && <option value={value}>{value}</option>}
    </select>
  );
}
export function PullBoard({
  root,
  main,
  name,
  api,
  list,
  branches = [],
  query = "",
  state = "",
  filters = {},
  detail: pr,
  canManage,
}: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [editing, setEditing] = useState(false);
  const [merged, setMerged] = useState(false);
  const [anchor, setAnchor] = useState<Anchor>();
  const path = root + "/pulls";
  const open = pr?.state === "open";
  const manage = open && canManage;
  async function submit(action: string, body: Record<string, unknown>, method = "POST") {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const response = await fetch(api + (pr ? `/${pr.number}${action && "/" + action}` : ""), {
        method,
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ ...body, revision: pr?.revision }),
      });
      const data = await response.json();
      if (!response.ok) {
        if (data.error === "merge_outcome_unknown") throw new Error();
        setError(
          Object.hasOwn(errors, data.error)
            ? errors[data.error]
            : response.status === 409
              ? "This revision changed. Copy your draft and reload before submitting."
              : response.status === 404
                ? "Pull request or branch not found."
                : "Could not save this change. Check the fields and your permissions.",
        );
        return;
      }
      if (data.source_branch_deleted === false) {
        setMerged(true);
        return;
      }
      window.location.assign(path + "/" + (pr?.number ?? data.number));
    } catch {
      setError(
        action === "merge"
          ? "Merge outcome unknown. Reload to check the status before trying again."
          : "Connection interrupted. Reload to verify the result.",
      );
    } finally {
      setBusy(false);
    }
  }
  return (
    <main className="mx-auto max-w-5xl space-y-6 px-5 py-8">
      <Link
        href={pr ? path : root}
        className="inline-flex items-center gap-2 text-sm text-muted-foreground hover:underline"
      >
        <ArrowLeft size={16} />
        {name}
        {pr ? " / Pull requests" : ""}
      </Link>
      <div className="flex items-center gap-3">
        <GitPullRequest className="shrink-0 text-muted-foreground" />
        <h1 className="break-words text-2xl font-semibold tracking-tight">
          {pr ? (
            <>
              {pr.title} <span className="font-normal text-muted-foreground">#{pr.number}</span>
            </>
          ) : (
            "Pull requests"
          )}
        </h1>
      </div>
      {error && (
        <p role="alert" className="sticky top-2 z-10 rounded-lg border bg-background p-3 text-destructive">
          {error}
        </p>
      )}
      {merged && (
        <p role="status" className="sticky top-2 z-10 rounded-lg border bg-background p-3">
          Merged. The source branch was kept: it is still in use, has moved, or you cannot delete it.{" "}
          <a className="underline" href={path + "/" + pr?.number}>
            Reload
          </a>
        </p>
      )}
      {list && (
        <>
          <details className={panel}>
            <summary className="cursor-pointer font-medium">Open a pull request</summary>
            <form
              className="grid gap-3"
              onSubmit={(e) => {
                e.preventDefault();
                const data = new FormData(e.currentTarget);
                void submit("", { ...Object.fromEntries(data), draft: data.has("draft") });
              }}
            >
              <div className="flex flex-wrap items-center gap-3">
                {["source", "target"].map((k) => (
                  <label key={k} className="flex items-center gap-2 text-sm capitalize">
                    {k}
                    <select className={field} name={k} required defaultValue={k === "target" ? main : ""}>
                      <option disabled value="">
                        Select a branch
                      </option>
                      {branches.map((b) => (
                        <option key={b}>{b}</option>
                      ))}
                    </select>
                  </label>
                ))}
              </div>
              <input required name="title" placeholder="Title" aria-label="Title" maxLength={256} className={field} />
              <textarea
                name="description"
                placeholder="What changed and why?"
                aria-label="Description"
                maxLength={32768}
                className={field}
              />
              <p className="text-sm text-muted-foreground">
                Only people who can read every affected file can see this discussion.
              </p>
              <label className="flex items-center gap-2 text-sm">
                <input type="checkbox" name="draft" />
                Open as a draft, which cannot be merged yet
              </label>
              <Button type="submit" disabled={busy} className="justify-self-start">
                <Plus />
                Create pull request
              </Button>
            </form>
          </details>
          <form className="flex flex-wrap gap-2">
            <input
              name="q"
              defaultValue={query}
              className={field + " min-w-0 flex-1"}
              placeholder="Search pull requests and comments"
              aria-label="Search"
            />
            <select className={field} name="state" defaultValue={state} aria-label="Status">
              <option value="">All states</option>
              {["open", "closed", "merged", "pending"].map((s) => (
                <option key={s}>{s}</option>
              ))}
            </select>
            <PersonFilter name="author" any="Any author" me="Opened by me" value={filters.author} />
            <PersonFilter name="reviewer" any="Any reviewer" me="Waiting for my review" value={filters.reviewer} />
            <select className={field} name="draft" defaultValue={filters.draft ?? ""} aria-label="Drafts">
              <option value="">Drafts included</option>
              <option value="false">No drafts</option>
              <option value="true">Drafts only</option>
            </select>
            <Button type="submit">Search</Button>
          </form>
          <div className="divide-y rounded-xl border">
            {list.items.map((item) => (
              <Link
                key={item.number}
                href={path + "/" + item.number}
                prefetch={false}
                className="flex items-center justify-between gap-4 p-4 hover:bg-muted/50"
              >
                <div className="min-w-0">
                  <p className="break-words font-medium">
                    <span className="mr-2 font-mono text-muted-foreground">#{item.number}</span>
                    {item.title}
                  </p>
                  <Branches pr={item} />
                </div>
                <span className="flex shrink-0 gap-2 text-xs">
                  {item.draft && <DraftBadge />}
                  <span className="rounded-full bg-muted px-3 py-1">{item.state}</span>
                </span>
              </Link>
            ))}
            {!list.items.length && (
              <p className="p-10 text-center text-sm text-muted-foreground">No matching pull requests.</p>
            )}
          </div>
          {list.before && (
            <Link
              className="text-sm underline"
              href={path + "?" + new URLSearchParams({ ...filters, q: query, state, before: String(list.before) })}
            >
              Older requests
            </Link>
          )}
        </>
      )}
      {pr && (
        <>
          <div className="flex flex-wrap items-center gap-3">
            <span className="rounded-full bg-muted px-3 py-1 text-sm">{pr.state}</span>
            {pr.draft && <DraftBadge />}
            <Branches pr={pr} />
            {manage && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void submit(pr.draft ? "ready" : "convert-to-draft", {})}
              >
                {pr.draft ? "Ready for review" : "Convert to draft"}
              </Button>
            )}
          </div>
          <section className={panel}>
            <div className="flex items-center justify-between gap-3">
              <p className="text-sm font-medium">{pr.opener} opened this request</p>
              {manage && !editing && (
                <Button variant="outline" size="sm" onClick={() => setEditing(true)}>
                  Edit
                </Button>
              )}
            </div>
            {editing ? (
              <form
                className="grid gap-3"
                onSubmit={(e) => {
                  e.preventDefault();
                  void submit("", Object.fromEntries(new FormData(e.currentTarget)), "PATCH");
                }}
              >
                <input
                  required
                  name="title"
                  aria-label="Title"
                  defaultValue={pr.title}
                  maxLength={256}
                  className={field}
                />
                <textarea
                  name="description"
                  aria-label="Description"
                  defaultValue={pr.description}
                  maxLength={32768}
                  rows={6}
                  className={field}
                />
                <p className="text-xs text-muted-foreground">Visible to everyone who can read all affected files.</p>
                <div className="flex gap-2">
                  <Button type="submit" disabled={busy}>
                    Save
                  </Button>
                  <Button type="button" variant="outline" onClick={() => setEditing(false)}>
                    Cancel
                  </Button>
                </div>
              </form>
            ) : (
              <p className="whitespace-pre-wrap break-words">{pr.description || "No description provided."}</p>
            )}
          </section>
          {(manage || pr.reviewers.length > 0) && (
            <section className={panel}>
              <h2 className="font-semibold">Requested reviewers</h2>
              {pr.reviewers.map(({ reviewer }) => (
                <div key={reviewer} className="flex items-center justify-between gap-3 text-sm">
                  <span className="break-all">{reviewer}</span>
                  {manage && (
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={busy}
                      aria-label={"Remove reviewer " + reviewer}
                      onClick={() => void submit("reviewers", { reviewer }, "DELETE")}
                    >
                      Remove
                    </Button>
                  )}
                </div>
              ))}
              {!pr.reviewers.length && <p className="text-sm text-muted-foreground">No review requested.</p>}
              {manage && (
                <form
                  className="flex flex-wrap gap-2"
                  onSubmit={(e) => {
                    e.preventDefault();
                    void submit("reviewers", Object.fromEntries(new FormData(e.currentTarget)));
                  }}
                >
                  <input
                    required
                    name="reviewer"
                    maxLength={320}
                    className={field + " min-w-0 flex-1"}
                    placeholder="Email or user ID of a workspace member"
                    aria-label="Reviewer"
                  />
                  <Button type="submit" disabled={busy}>
                    Request review
                  </Button>
                </form>
              )}
            </section>
          )}
          <h2 className="font-semibold">Changed files ({pr.files.length})</h2>
          {pr.files.map((file) => (
            <details open className="overflow-hidden rounded-xl border" key={file.path}>
              <summary className="cursor-pointer break-all bg-muted/50 px-4 py-3 font-mono text-sm">
                {file.path}
              </summary>
              <div className="overflow-auto font-mono text-xs leading-6">
                {diffLines(file.diff).map((l, i) => (
                  <div
                    key={i}
                    className={
                      "flex min-w-max " +
                      (l.old && !l.new ? "bg-red-500/10" : l.new && !l.old ? "bg-emerald-500/10" : "")
                    }
                  >
                    {(["old", "new"] as const).map((side) => (
                      <button
                        key={side}
                        disabled={!open || !l[side]}
                        title="Comment on this line"
                        className="w-12 px-2 text-right text-muted-foreground enabled:cursor-pointer enabled:hover:bg-primary enabled:hover:text-primary-foreground"
                        onClick={() => {
                          setAnchor({ path: file.path, side, line: l[side]! });
                          document.getElementById("comment")?.focus();
                        }}
                      >
                        {l[side]}
                      </button>
                    ))}
                    <pre className="px-3">{l.content}</pre>
                  </div>
                ))}
              </div>
            </details>
          ))}
          <section className={panel}>
            <h2 className="font-semibold">Discussion</h2>
            {pr.feedback
              .filter((f) => !f.parent_comment_id)
              .map((f) => (
                <Thread
                  key={f.id}
                  root={f}
                  replies={pr.feedback.filter((reply) => reply.parent_comment_id === f.id)}
                  open={open}
                  manage={manage}
                  busy={busy}
                  submit={submit}
                />
              ))}
            {!pr.feedback.length && <p className="text-sm text-muted-foreground">No comments yet.</p>}
            {open && (
              <form
                className="grid gap-3"
                onSubmit={(e) => {
                  e.preventDefault();
                  const data = new FormData(e.currentTarget);
                  const opinion = data.get("opinion");
                  const body = data.get("body");
                  void (opinion
                    ? submit("reviews", { opinion, body: body || undefined })
                    : submit("comments", { body, ...anchor }));
                }}
              >
                {anchor && (
                  <button
                    type="button"
                    className="text-left font-mono text-xs underline"
                    onClick={() => setAnchor(undefined)}
                  >
                    {anchor.path} · {anchor.side} line {anchor.line} · Remove anchor
                  </button>
                )}
                <textarea
                  className={field}
                  id="comment"
                  name="body"
                  aria-label="Comment"
                  placeholder="Leave a comment or select a line number above"
                  maxLength={32768}
                />
                <p className="text-xs text-muted-foreground">Visible to everyone who can read all affected files.</p>
                <div className="flex flex-wrap gap-2">
                  {!anchor && (
                    <select className={field} name="opinion" aria-label="Review">
                      <option value="">Comment</option>
                      <option value="approve">Approve</option>
                      <option value="request_changes">Request changes</option>
                    </select>
                  )}
                  <Button type="submit" disabled={busy}>
                    Submit
                  </Button>
                </div>
              </form>
            )}
          </section>
          {pr.checks.length > 0 && (
            <section className={panel}>
              <h2 className="font-semibold">Checks</h2>
              {pr.checks.map((c, i) => (
                <div className="flex justify-between" key={i}>
                  {c.name}
                  <span>{c.conclusion ?? c.state}</span>
                </div>
              ))}
            </section>
          )}
          {open && (
            <div className="flex flex-wrap items-center justify-between gap-3">
              {pr.writable && (
                <form
                  className="flex flex-wrap items-center gap-2"
                  onSubmit={(e) => {
                    e.preventDefault();
                    const data = new FormData(e.currentTarget);
                    void submit("merge", {
                      strategy: data.get("strategy"),
                      operation: crypto.randomUUID(),
                      ...(data.has("delete") ? { delete_source_branch: true } : {}),
                    });
                  }}
                >
                  <select name="strategy" className={field} aria-label="Merge strategy">
                    <option value="rebase">Rebase and fast-forward</option>
                    <option value="squash">Squash</option>
                    <option value="merge">Merge commit</option>
                  </select>
                  <Button type="submit" disabled={busy || merged || pr.draft}>
                    Merge
                  </Button>
                  {pr.source !== main && (
                    <label className="flex items-center gap-2 text-sm">
                      <input type="checkbox" name="delete" />
                      Delete the source branch
                    </label>
                  )}
                  {pr.draft && (
                    <span className="text-sm text-muted-foreground">Mark this draft as ready before merging.</span>
                  )}
                </form>
              )}
              {manage && (
                <Button variant="outline" disabled={busy || merged} onClick={() => void submit("close", {})}>
                  Close request
                </Button>
              )}
            </div>
          )}
          {pr.state === "pending" && <p role="status">Publication pending confirmation. Reload to check the result.</p>}
        </>
      )}
    </main>
  );
}
