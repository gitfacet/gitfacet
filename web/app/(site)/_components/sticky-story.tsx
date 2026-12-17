"use client";

import { useEffect, useRef, useState } from "react";

export interface StoryChapter {
  /** Short name on the progress rail. */
  name: string;
  /** Faint word before the name in the rail, so the labels read as one sentence. */
  joiner?: string;
  /** Accent of the chapter: one of the brand colors. */
  tone: "git" | "auth" | "skills" | "success";
  title: string;
  body: React.ReactNode;
  visual: React.ReactNode;
}


/**
 * The home page story. On a wide screen a rail of the chapters sticks under the site header and
 * fills as the chapters (title and text beside their visual) scroll below it; the chapter at the
 * reading line is at full strength, the others are faded. On a narrow screen it is a plain list.
 */
export function StickyStory({ chapters, label }: { chapters: StoryChapter[]; label: string }) {
  const root = useRef<HTMLElement>(null);
  const items = useRef<(HTMLElement | null)[]>([]);
  const [active, setActive] = useState(0);

  // The active chapter is the one crossing the reading line, a little above the middle.
  useEffect(() => {
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          const i = items.current.indexOf(entry.target as HTMLElement);
          if (i >= 0) setActive(i);
        }
      },
      { rootMargin: "-40% 0px -60% 0px" },
    );
    items.current.forEach((el) => el && observer.observe(el));
    return () => observer.disconnect();
  }, [chapters.length]);

  // Progress through the whole story, for the rail: written to a CSS variable, no re-render.
  useEffect(() => {
    const el = root.current;
    if (!el) return;
    let raf = 0;
    const measure = () => {
      raf = 0;
      const first = items.current[0]?.getBoundingClientRect();
      const last = items.current[chapters.length - 1]?.getBoundingClientRect();
      if (!first || !last) return;
      const line = window.innerHeight * 0.4;
      const p = (line - first.top) / Math.max(1, last.bottom - first.top);
      el.style.setProperty("--story-p", String(Math.min(1, Math.max(0, p))));
      paintRail();
    };
    // The rail hides what scrolls under it with the background of the chapters behind it: chapters
    // alternate between two colors, and where two meet under the rail, it shows a part of each.
    const paintRail = () => {
      const rail = el.querySelector<HTMLElement>(".gf-story-rail");
      if (!rail) return;
      const { top, bottom } = rail.getBoundingClientRect();
      const color = (i: number) => (i % 2 === 1 ? "var(--color-sunken)" : "var(--color-bg)");
      const stops: string[] = [];
      let current = "var(--color-bg)";
      let from = 0;
      items.current.forEach((c, i) => {
        const r = c?.getBoundingClientRect();
        if (!r || r.bottom <= top || r.top >= bottom) return;
        const start = Math.max(0, r.top - top);
        if (start > from) stops.push(`${current} ${from}px ${start}px`);
        current = color(i);
        from = start;
        const end = Math.min(bottom - top, r.bottom - top);
        stops.push(`${current} ${from}px ${end}px`);
        from = end;
        current = "var(--color-bg)";
      });
      if (from < bottom - top) stops.push(`${current} ${from}px 100%`);
      rail.style.background = `linear-gradient(${stops.join(", ")})`;
    };
    const onScroll = () => {
      if (!raf) raf = requestAnimationFrame(measure);
    };
    measure();
    window.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("resize", onScroll);
    return () => {
      cancelAnimationFrame(raf);
      window.removeEventListener("scroll", onScroll);
      window.removeEventListener("resize", onScroll);
    };
  }, [chapters.length]);

  const goTo = (i: number) => {
    const target = items.current[i];
    const bar = root.current?.querySelector(".gf-story-bar");
    if (!target || !bar) return;
    const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    // Land the chapter just below the rail once it is stuck under the site header. Measure the
    // stuck position, not the current one: from the top of the page the rail is still in the flow.
    const stuckTop = parseFloat(getComputedStyle(bar).top) || 0;
    const offset = stuckTop + (bar as HTMLElement).offsetHeight + 24;
    window.scrollTo({
      top: target.getBoundingClientRect().top + window.scrollY - offset,
      behavior: reduce ? "auto" : "smooth",
    });
  };

  return (
    <section
      ref={root}
      className="gf-story"
      aria-label={label}
      data-tone={chapters[active].tone}
      style={{ "--story-n": chapters.length } as React.CSSProperties}
    >
      <div className="gf-story-bar">
        <div className="gf-container">
          <nav className="gf-story-rail" aria-label="Chapters">
            <ol>
              {chapters.map((c, i) => (
                <li key={c.name} data-tone={c.tone} style={{ "--i": i } as React.CSSProperties}>
                  <button type="button" onClick={() => goTo(i)} aria-current={i === active ? "step" : undefined}>
                    {c.joiner ? <span className="gf-story-rail-joiner">{c.joiner}</span> : null}
                    {c.name}
                  </button>
                </li>
              ))}
            </ol>
          </nav>
        </div>
      </div>

      <div className="gf-container gf-story-chapters">
        {chapters.map((c, i) => (
          <article
            key={c.name}
            ref={(el) => {
              items.current[i] = el;
            }}
            className="gf-story-chapter"
            data-tone={c.tone}
            data-active={i === active || undefined}
          >
            <div className="gf-story-body">
              <div className="gf-story-head">
                <p className="gf-label gf-story-n">
                  {c.name}
                </p>
                <h2>{c.title}</h2>
              </div>
              {c.body}
            </div>
            <div className="gf-story-visual">{c.visual}</div>
          </article>
        ))}
      </div>
    </section>
  );
}
