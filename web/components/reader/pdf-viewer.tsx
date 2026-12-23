"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import type { PDFDocumentLoadingTask, PDFDocumentProxy, PDFPageProxy, RenderTask } from "pdfjs-dist";
import { ChevronDown, ChevronUp, Download, Minus, Plus } from "lucide-react";
import { cn } from "@/lib/utils";
import { clampPdfWidth, currentPdfPage, pdfOutputScale } from "@/lib/pdf-layout";
import "./pdf-viewer.css";

type PdfJs = typeof import("pdfjs-dist");
type Loaded = { lib: PdfJs; doc: PDFDocumentProxy; ratio: number };

/** PDF.js runs in the browser only, and is only downloaded by pages that show a PDF. */
async function loadPdfJs(): Promise<PdfJs> {
  const lib = (await import("pdfjs-dist/legacy/build/pdf.mjs")) as unknown as PdfJs;
  lib.GlobalWorkerOptions.workerSrc = new URL("pdfjs-dist/legacy/build/pdf.worker.min.mjs", import.meta.url).toString();
  return lib;
}

/**
 * A PDF as part of the page: its sheets stacked in the reader's column, scrolling with it. Drag a
 * side (or zoom) to resize; the controls show on hover, and always on touch screens.
 */
export function PdfViewer({ href, name }: { href: string; name: string }) {
  const root = useRef<HTMLDivElement>(null);
  const sheets = useRef<(HTMLDivElement | null)[]>([]);
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [failed, setFailed] = useState<"password" | "unreadable" | null>(null);
  const [scroller, setScroller] = useState<HTMLElement | null>(null);
  // `column` is the reader's text column, `room` the widest a sheet can be without scrolling sideways.
  const [space, setSpace] = useState({ column: 0, room: 0 });
  const [chosen, setChosen] = useState<number | null>(null); // width picked by the reader; null fits the column
  const [page, setPage] = useState(1);

  useEffect(() => {
    let stopped = false;
    let task: PDFDocumentLoadingTask | null = null;
    (async () => {
      try {
        const lib = await loadPdfJs();
        if (stopped) return;
        task = lib.getDocument({
          url: href,
          cMapUrl: "/api/pdfjs/cmaps/",
          standardFontDataUrl: "/api/pdfjs/standard_fonts/",
          wasmUrl: "/api/pdfjs/wasm/",
          useWasm: false, // the site's Content-Security-Policy refuses WebAssembly: use the plain JS decoders
        });
        const doc = await task.promise;
        const { width, height } = (await doc.getPage(1)).getViewport({ scale: 1 });
        if (!stopped) setLoaded({ lib, doc, ratio: height / width });
      } catch (err) {
        if (!stopped) setFailed((err as Error)?.name === "PasswordException" ? "password" : "unreadable");
      }
    })();
    return () => {
      stopped = true;
      void task?.destroy();
    };
  }, [href]);

  useEffect(() => {
    const el = root.current;
    const scroll = el?.closest<HTMLElement>("[data-reader-scroll]");
    if (!el || !scroll) return;
    setScroller(scroll);
    const measure = () => setSpace({ column: el.clientWidth, room: Math.max(el.clientWidth, scroll.clientWidth - 48) });
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    observer.observe(scroll);
    measure();
    return () => observer.disconnect();
  }, []);

  const count = loaded?.doc.numPages ?? 0;
  useEffect(() => {
    if (!scroller || !count) return;
    let frame = 0;
    const update = () => {
      frame = 0;
      const box = scroller.getBoundingClientRect();
      setPage(currentPdfPage(sheets.current.slice(0, count).map((s) => s?.getBoundingClientRect().top ?? Infinity), box.top + box.height / 2));
    };
    const onScroll = () => (frame ||= requestAnimationFrame(update));
    scroller.addEventListener("scroll", onScroll, { passive: true });
    update();
    return () => {
      scroller.removeEventListener("scroll", onScroll);
      cancelAnimationFrame(frame);
    };
  }, [scroller, count]);

  const goTo = useCallback((n: number) => sheets.current[n - 1]?.scrollIntoView({ block: "start" }), []);

  const width = clampPdfWidth(chosen ?? space.column, space.room);
  const frame = Math.min(width, space.room);

  /** Resizes while keeping the same spot of the document under the middle of the window. */
  const resize = useCallback((next: number) => {
    const sheet = sheets.current[page - 1];
    const box = scroller?.getBoundingClientRect();
    const before = sheet?.getBoundingClientRect();
    setChosen(clampPdfWidth(next, space.room));
    if (!sheet || !scroller || !box || !before?.height) return;
    const middle = box.top + box.height / 2;
    const spot = (middle - before.top) / before.height;
    if (spot < 0) return;
    requestAnimationFrame(() => {
      const after = sheet.getBoundingClientRect();
      scroller.scrollTop += after.top + spot * after.height - middle;
    });
  }, [page, scroller, space.room]);

  if (failed) {
    return (
      <div className="my-4 rounded-md bg-muted/70 px-4 py-3 text-sm text-muted-foreground">
        {failed === "password" ? "This PDF is protected by a password. " : "This PDF couldn't be shown here. "}
        <a href={href} target="_blank" rel="noreferrer noopener" className="font-medium text-foreground underline underline-offset-4">
          Open it in a new tab
        </a>
      </div>
    );
  }

  return (
    <div ref={root}>
      <div className="group/pdf relative" style={space.column ? { width: frame, marginLeft: (space.column - frame) / 2 } : undefined}>
        {loaded && space.column > 0 ? (
          <>
            <div className="overflow-x-auto overflow-y-hidden">
              <div className="space-y-4" style={{ width }}>
                {Array.from({ length: count }, (_, i) => (
                  <Sheet
                    key={i}
                    ref={(el) => { sheets.current[i] = el; }}
                    loaded={loaded}
                    number={i + 1}
                    count={count}
                    width={width}
                    scroller={scroller}
                    goTo={goTo}
                  />
                ))}
              </div>
            </div>
            <Handle side="left" width={frame} onResize={resize} />
            <Handle side="right" width={frame} onResize={resize} />
            <div className="pointer-events-none sticky bottom-6 z-10 mt-4 flex justify-center">
              <div
                role="toolbar"
                aria-label="PDF controls"
                className="pointer-events-auto flex items-center gap-0.5 rounded-lg border bg-background/95 p-1 text-xs text-muted-foreground opacity-0 shadow-md backdrop-blur transition-opacity group-hover/pdf:opacity-100 focus-within:opacity-100 pointer-coarse:opacity-100"
              >
                <Control label="Previous page" disabled={page <= 1} onClick={() => goTo(page - 1)}><ChevronUp className="size-4" /></Control>
                <PageNumber page={page} count={count} goTo={goTo} />
                <Control label="Next page" disabled={page >= count} onClick={() => goTo(page + 1)}><ChevronDown className="size-4" /></Control>
                <span className="mx-1 h-4 w-px bg-border" />
                <Control label="Zoom out" disabled={width <= clampPdfWidth(0, space.room)} onClick={() => resize(width / 1.25)}><Minus className="size-4" /></Control>
                <button type="button" title="Fit to column" onClick={() => resize(space.column)} className="h-7 min-w-11 rounded-md px-1 tabular-nums hover:bg-muted hover:text-foreground">
                  {Math.round((width / space.column) * 100)}%
                </button>
                <Control label="Zoom in" disabled={width >= clampPdfWidth(Infinity, space.room)} onClick={() => resize(width * 1.25)}><Plus className="size-4" /></Control>
                <span className="mx-1 h-4 w-px bg-border" />
                <a href={href} download={name} title="Download" aria-label="Download" className="flex size-7 items-center justify-center rounded-md hover:bg-muted hover:text-foreground">
                  <Download className="size-4" />
                </a>
              </div>
            </div>
          </>
        ) : (
          <div role="status" aria-label="Loading PDF" className="aspect-[1/1.3] w-full animate-pulse rounded-md border bg-muted/50" />
        )}
      </div>
    </div>
  );
}

function Control({ label, disabled, onClick, children }: { label: string; disabled: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <button type="button" title={label} aria-label={label} disabled={disabled} onClick={onClick} className="flex size-7 items-center justify-center rounded-md hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-35">
      {children}
    </button>
  );
}

function PageNumber({ page, count, goTo }: { page: number; count: number; goTo: (n: number) => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  const submit = () => {
    const n = Number(draft);
    if (draft && Number.isInteger(n)) goTo(Math.min(Math.max(n, 1), count));
    setDraft(null);
  };
  return (
    <span className="flex items-center gap-1 px-1 tabular-nums">
      <input
        aria-label={`Page, of ${count}`}
        inputMode="numeric"
        value={draft ?? page}
        onFocus={(e) => e.target.select()}
        onChange={(e) => setDraft(e.target.value.replace(/\D/g, ""))}
        onBlur={submit}
        onKeyDown={(e) => {
          if (e.key === "Enter") submit();
          if (e.key === "Escape") setDraft(null);
        }}
        style={{ width: `${String(count).length + 1.5}ch` }}
        className="h-6 rounded bg-transparent text-center text-foreground outline-none hover:bg-muted focus:bg-muted"
      />
      / {count}
    </span>
  );
}

/** A side of the document, to drag. Pointer only: the zoom buttons do the same from the keyboard. */
function Handle({ side, width, onResize }: { side: "left" | "right"; width: number; onResize: (width: number) => void }) {
  const start = useRef<{ x: number; width: number } | null>(null);
  return (
    <div
      aria-hidden
      onPointerDown={(e) => {
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        start.current = { x: e.clientX, width };
      }}
      onPointerMove={(e) => {
        if (!start.current) return;
        const moved = (e.clientX - start.current.x) * (side === "left" ? -1 : 1);
        onResize(start.current.width + moved * 2); // the document stays centered: both sides move
      }}
      onLostPointerCapture={() => { start.current = null; }}
      className={cn("absolute inset-y-0 hidden w-4 cursor-ew-resize touch-none pointer-fine:block", side === "left" ? "-left-4" : "-right-4")}
    >
      <span className="sticky top-1/2 mx-auto block h-14 w-1.5 rounded-full bg-foreground/25 opacity-0 transition-opacity group-hover/pdf:opacity-100" />
    </div>
  );
}

type Link = { key: string; style: React.CSSProperties; url?: string; dest?: unknown };

/** One page. It is only drawn when it comes near the window, and dropped once far from it. */
function Sheet({ ref, loaded, number, count, width, scroller, goTo }: {
  ref: (el: HTMLDivElement | null) => void;
  loaded: Loaded;
  number: number;
  count: number;
  width: number;
  scroller: HTMLElement | null;
  goTo: (n: number) => void;
}) {
  const { lib, doc } = loaded;
  const own = useRef<HTMLDivElement | null>(null);
  const picture = useRef<HTMLDivElement>(null);
  const text = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(false);
  const [page, setPage] = useState<PDFPageProxy | null>(null);
  const [links, setLinks] = useState<Link[]>([]);
  // Drawing waits for the width to settle; meanwhile the sheet already drawn stretches.
  const [drawn, setDrawn] = useState(width);
  useEffect(() => {
    const timer = setTimeout(() => setDrawn(width), 150);
    return () => clearTimeout(timer);
  }, [width]);

  useEffect(() => {
    if (!own.current) return;
    const observer = new IntersectionObserver(([e]) => setNear(e.isIntersecting), { root: scroller, rootMargin: "100% 0px" });
    observer.observe(own.current);
    return () => observer.disconnect();
  }, [scroller]);

  useEffect(() => {
    if (!near || page) return;
    let stopped = false;
    doc.getPage(number).then((p) => !stopped && setPage(p), () => {});
    return () => { stopped = true; };
  }, [near, page, doc, number]);

  // The picture.
  useEffect(() => {
    const holder = picture.current;
    if (!near || !page || !holder) return;
    const viewport = page.getViewport({ scale: drawn / page.getViewport({ scale: 1 }).width });
    const scale = pdfOutputScale(viewport.width, viewport.height, window.devicePixelRatio || 1);
    const canvas = document.createElement("canvas");
    canvas.width = Math.floor(viewport.width * scale);
    canvas.height = Math.floor(viewport.height * scale);
    canvas.className = "block size-full";
    const task: RenderTask = page.render({ canvas, viewport, transform: scale === 1 ? undefined : [scale, 0, 0, scale, 0, 0] });
    task.promise.then(() => holder.replaceChildren(canvas), () => {}); // rejected when cancelled
    return () => task.cancel();
  }, [near, page, drawn]);
  useEffect(() => {
    if (!near) picture.current?.replaceChildren();
  }, [near]);

  // The selectable text and the links, laid over it. Both follow the width through CSS.
  useEffect(() => {
    const holder = text.current;
    if (!near || !page || !holder) return;
    let stopped = false;
    const viewport = page.getViewport({ scale: 1 });
    const layer = new lib.TextLayer({ textContentSource: page.streamTextContent(), container: holder, viewport });
    layer.render().catch(() => {});
    page.getAnnotations().then((all) => {
      if (stopped) return;
      setLinks(all.filter((a) => a.subtype === "Link" && (a.url || a.dest)).map((a) => {
        const [x1, y1] = viewport.convertToViewportPoint(a.rect[0], a.rect[1]) as number[];
        const [x2, y2] = viewport.convertToViewportPoint(a.rect[2], a.rect[3]) as number[];
        const pct = (v: number, total: number) => `${(v / total) * 100}%`;
        return {
          key: a.id,
          url: a.url, // PDF.js only sets it for http, https, mailto, ftp and tel
          dest: a.dest,
          style: { left: pct(Math.min(x1, x2), viewport.width), top: pct(Math.min(y1, y2), viewport.height), width: pct(Math.abs(x2 - x1), viewport.width), height: pct(Math.abs(y2 - y1), viewport.height) },
        };
      }));
    }, () => {});
    return () => {
      stopped = true;
      layer.cancel();
      holder.replaceChildren();
      setLinks([]);
    };
  }, [near, page, lib]);

  const follow = async (dest: unknown) => {
    try {
      const target = typeof dest === "string" ? await doc.getDestination(dest) : dest;
      const first = Array.isArray(target) ? target[0] : null;
      if (typeof first === "number") goTo(first + 1);
      else if (first) goTo((await doc.getPageIndex(first)) + 1);
    } catch {
      // A link to nowhere: stay here.
    }
  };

  const size = page?.getViewport({ scale: 1 });
  return (
    <div
      ref={(el) => {
        own.current = el;
        ref(el);
      }}
      role="group"
      aria-label={`Page ${number} of ${count}`}
      className="relative scroll-mt-14 overflow-hidden rounded-md border bg-white"
      style={{ aspectRatio: size ? `${size.width} / ${size.height}` : `1 / ${loaded.ratio}`, "--total-scale-factor": size ? width / size.width : 1 } as React.CSSProperties}
    >
      <div ref={picture} className="absolute inset-0" />
      <div ref={text} className="pdf-text" />
      {links.map((l) =>
        l.url ? (
          <a key={l.key} href={l.url} target="_blank" rel="noreferrer noopener" aria-label={l.url} title={l.url} style={l.style} className="absolute z-[2] rounded-sm hover:bg-blue-500/10" />
        ) : (
          <button key={l.key} type="button" aria-label="Go to the linked page" onClick={() => void follow(l.dest)} style={l.style} className="absolute z-[2] cursor-pointer rounded-sm hover:bg-blue-500/10" />
        ),
      )}
    </div>
  );
}
