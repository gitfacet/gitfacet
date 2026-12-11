// Renders parsed markdown as React elements (never as HTML), styled like a Notion page.
import Link from "next/link";
import { ImageIcon } from "lucide-react";
import type { Block, Inline } from "@/lib/reader";
import { resolveRelative } from "@/lib/reader";
import { cn } from "@/lib/utils";

/** Turns a link target into a reader URL (relative), an external URL, or `null` (unsafe scheme). */
export type LinkResolver = (repoPath: string, hash: string) => string;

type Ctx = { file: string; link: LinkResolver };

function target(href: string, ctx: Ctx): { href: string; external: boolean } | null {
  if (href.startsWith("#")) return { href, external: false };
  if (/^(https?:|mailto:)/i.test(href)) return { href, external: true };
  if (/^[a-z][a-z0-9+.-]*:/i.test(href) || href.startsWith("//")) return null; // javascript:, data:, protocol-relative…
  const path = resolveRelative(ctx.file, href);
  if (path === null) return null;
  const hash = href.includes("#") ? href.slice(href.indexOf("#")) : "";
  return { href: ctx.link(path, hash), external: false };
}

function Inlines({ c, ctx }: { c: Inline[]; ctx: Ctx }) {
  return (
    <>
      {c.map((n, i) => {
        switch (n.t) {
          case "text":
            return n.v;
          case "br":
            return <br key={i} />;
          case "code":
            return (
              <code key={i} className="rounded-[4px] bg-muted px-[0.35em] py-[0.15em] font-mono text-[0.85em] text-rose-600 dark:text-rose-400">
                {n.v}
              </code>
            );
          case "strong":
            return (
              <strong key={i} className="font-semibold">
                <Inlines c={n.c} ctx={ctx} />
              </strong>
            );
          case "em":
            return (
              <em key={i}>
                <Inlines c={n.c} ctx={ctx} />
              </em>
            );
          case "del":
            return (
              <del key={i} className="text-muted-foreground">
                <Inlines c={n.c} ctx={ctx} />
              </del>
            );
          case "link": {
            const t = target(n.href, ctx);
            const cls = "text-foreground underline decoration-foreground/30 underline-offset-[3px] transition-colors hover:decoration-foreground";
            if (!t) return <Inlines key={i} c={n.c} ctx={ctx} />;
            return t.external ? (
              <a key={i} href={t.href} target="_blank" rel="noreferrer noopener" className={cls}>
                <Inlines c={n.c} ctx={ctx} />
              </a>
            ) : (
              <Link key={i} href={t.href} className={cls}>
                <Inlines c={n.c} ctx={ctx} />
              </Link>
            );
          }
          case "image":
            // External images only: files inside the repository are not served as images yet.
            return /^https:\/\//i.test(n.src) ? (
              // eslint-disable-next-line @next/next/no-img-element
              <img key={i} src={n.src} alt={n.alt} className="my-2 inline-block max-w-full rounded-md" referrerPolicy="no-referrer" />
            ) : (
              <span key={i} className="inline-flex items-center gap-1 rounded-md bg-muted px-1.5 py-0.5 text-sm text-muted-foreground">
                <ImageIcon className="size-3.5" />
                {n.alt || n.src}
              </span>
            );
        }
      })}
    </>
  );
}

const HEADING: Record<number, string> = {
  1: "mt-8 mb-1 text-[1.875em] font-bold leading-tight",
  2: "mt-7 mb-px text-[1.5em] font-semibold leading-tight",
  3: "mt-5 mb-px text-[1.25em] font-semibold leading-snug",
  4: "mt-4 text-[1.1em] font-semibold",
  5: "mt-4 font-semibold",
  6: "mt-4 font-semibold text-muted-foreground",
};

function Blocks({ blocks, ctx, tight }: { blocks: Block[]; ctx: Ctx; tight?: boolean }) {
  return (
    <>
      {blocks.map((b, i) => {
        switch (b.t) {
          case "heading": {
            const H = `h${b.level}` as "h1";
            return (
              <H key={i} id={b.id} className={cn("group scroll-mt-20 tracking-tight first:mt-0", HEADING[b.level])}>
                <Inlines c={b.c} ctx={ctx} />
              </H>
            );
          }
          case "p":
            return (
              <p key={i} className={cn("leading-7", tight ? "my-0" : "my-1.5 py-0.5")}>
                <Inlines c={b.c} ctx={ctx} />
              </p>
            );
          case "code":
            return (
              <div key={i} className="group relative my-3 rounded-md bg-muted/70">
                {b.lang && <div className="px-4 pt-2.5 text-xs text-muted-foreground">{b.lang}</div>}
                <pre className={cn("overflow-x-auto px-4 pb-4 font-mono text-[13px] leading-6", b.lang ? "pt-1.5" : "pt-4")}>
                  <code>{b.v}</code>
                </pre>
              </div>
            );
          case "quote":
            return (
              <blockquote key={i} className="my-2 border-l-[3px] border-foreground px-4 py-0.5 text-[1.05em]">
                <Blocks blocks={b.c} ctx={ctx} />
              </blockquote>
            );
          case "hr":
            return <hr key={i} className="my-4 border-border" />;
          case "table":
            return (
              <div key={i} className="my-3 overflow-x-auto">
                <table className="w-full border-collapse text-sm">
                  <thead>
                    <tr>
                      {b.head.map((h, k) => (
                        <th key={k} style={{ textAlign: b.align[k] ?? "left" }} className="border bg-muted/50 px-3 py-2 font-medium">
                          <Inlines c={h} ctx={ctx} />
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {b.rows.map((r, ri) => (
                      <tr key={ri}>
                        {r.map((cell, k) => (
                          <td key={k} style={{ textAlign: b.align[k] ?? "left" }} className="border px-3 py-2 align-top">
                            <Inlines c={cell} ctx={ctx} />
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            );
          case "list": {
            const L = b.ordered ? "ol" : "ul";
            const isTasks = b.items.some((it) => it.task !== null);
            return (
              <L
                key={i}
                start={b.ordered && b.start !== 1 ? b.start : undefined}
                className={cn("my-1 space-y-1", isTasks ? "list-none pl-1" : b.ordered ? "list-decimal pl-6" : "list-disc pl-6", "marker:text-foreground/70")}
              >
                {b.items.map((it, k) => (
                  <li key={k} className={cn("pl-1 leading-7", it.task !== null && "flex items-start gap-2")}>
                    {it.task !== null && (
                      <span
                        aria-label={it.task ? "Done" : "To do"}
                        className={cn(
                          "mt-[5px] flex size-4 shrink-0 items-center justify-center rounded-[3px] border",
                          it.task ? "border-sky-600 bg-sky-600 text-white" : "border-foreground/40",
                        )}
                      >
                        {it.task && (
                          <svg viewBox="0 0 14 14" className="size-3" aria-hidden>
                            <path d="M3 7.5l2.5 2.5L11 4.5" fill="none" stroke="currentColor" strokeWidth="2" />
                          </svg>
                        )}
                      </span>
                    )}
                    <div className={cn("min-w-0", it.task && "text-muted-foreground line-through")}>
                      <Blocks blocks={it.c} ctx={ctx} tight />
                    </div>
                  </li>
                ))}
              </L>
            );
          }
        }
      })}
    </>
  );
}

export function Markdown({ blocks, file, link }: { blocks: Block[]; file: string; link: LinkResolver }) {
  return (
    <div className="text-[16px] text-foreground/90">
      <Blocks blocks={blocks} ctx={{ file, link }} />
    </div>
  );
}
