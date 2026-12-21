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
};
type Anchor = { path: string; side: "new" | "old"; line: number };
export type PullList = { items: Summary[]; total: number; before: number | null };
export type PullDetail = Summary & {
  description: string;
  writable: boolean;
  files: Patch;
  feedback: ({
    id: string;
    author: string;
    opinion: string | null;
    body: string;
    outdated: boolean;
  } & Partial<Anchor>)[];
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
  branches?: string[];
  detail?: PullDetail;
  canClose?: boolean;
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
export function PullBoard({
  root,
  main,
  name,
  api,
  list,
  branches = [],
  query = "",
  state = "",
  detail: pr,
  canClose,
}: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [anchor, setAnchor] = useState<Anchor>();
  const path = root + "/pulls";
  const open = pr?.state === "open";
  async function submit(action: string, body: Record<string, unknown>) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const response = await fetch(api + (pr ? `/${pr.number}/${action}` : ""), {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ ...body, revision: pr?.revision }),
      });
      const data = await response.json();
      if (!response.ok) {
        if (data.error === "merge_outcome_unknown") throw new Error();
        setError(
          data.error === "merge_refused"
            ? "The merge was refused. Check for conflicts or try rebase for changes with different readers."
            : response.status === 409
              ? "This revision changed. Copy your draft and reload before submitting."
              : response.status === 404
                ? "Pull request or branch not found."
                : "Could not save this change. Check the fields and your permissions.",
        );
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
      {list && (
        <>
          <details className={panel}>
            <summary className="cursor-pointer font-medium">Open a pull request</summary>
            <form
              className="grid gap-3"
              onSubmit={(e) => {
                e.preventDefault();
                void submit("", Object.fromEntries(new FormData(e.currentTarget)));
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
              <Button type="submit" disabled={busy} className="justify-self-start">
                <Plus />
                Create pull request
              </Button>
            </form>
          </details>
          <form className="flex gap-2">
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
                <span className="rounded-full bg-muted px-3 py-1 text-xs">{item.state}</span>
              </Link>
            ))}
            {!list.items.length && (
              <p className="p-10 text-center text-sm text-muted-foreground">No matching pull requests.</p>
            )}
          </div>
          {list.before && (
            <Link
              className="text-sm underline"
              href={path + "?" + new URLSearchParams({ q: query, state, before: String(list.before) })}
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
            <Branches pr={pr} />
          </div>
          <section className={panel}>
            <p className="text-sm font-medium">{pr.opener} opened this request</p>
            <p className="whitespace-pre-wrap break-words">{pr.description || "No description provided."}</p>
          </section>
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
            {pr.feedback.map((f) => (
              <article key={f.id} className="space-y-2 border-t pt-3">
                <p className="text-sm font-medium">
                  {f.author} {f.opinion?.replaceAll("_", " ")} {f.outdated && " · Outdated"}
                </p>
                {f.path && (
                  <code className="text-xs">
                    {f.path} · {f.side} line {f.line}
                  </code>
                )}
                <p className="whitespace-pre-wrap break-words">{f.body}</p>
              </article>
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
                  className="flex items-center gap-2"
                  onSubmit={(e) => {
                    e.preventDefault();
                    void submit("merge", {
                      strategy: new FormData(e.currentTarget).get("strategy"),
                      operation: crypto.randomUUID(),
                    });
                  }}
                >
                  <select name="strategy" className={field} aria-label="Merge strategy">
                    <option value="rebase">Rebase and fast-forward</option>
                    <option value="squash">Squash</option>
                    <option value="merge">Merge commit</option>
                  </select>
                  <Button type="submit" disabled={busy}>
                    Merge
                  </Button>
                </form>
              )}
              {canClose && (
                <Button variant="outline" disabled={busy} onClick={() => void submit("close", {})}>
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
