"use client";

import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";

export interface TerminalLine {
  /** "cmd" is typed character by character after a "$ " prompt; the others appear whole, like output. */
  kind: "cmd" | "comment" | "ok" | "out" | "blank";
  text?: string;
}

/** One step of the animation: from `at` ms on, lines before `line` are complete and `line` shows `chars`. */
interface Frame {
  at: number;
  line: number;
  chars: number;
}

const CHAR_MS = 18;
const PROMPT_MS = 320;
const AFTER_COMMAND_MS = 280;
const AFTER_LINE_MS = 220;

function buildFrames(lines: TerminalLine[]): Frame[] {
  const frames: Frame[] = [];
  let at = AFTER_LINE_MS;
  lines.forEach(({ kind, text = "" }, line) => {
    if (kind !== "cmd") {
      frames.push({ at, line, chars: text.length });
      if (kind !== "blank") at += AFTER_LINE_MS;
      return;
    }
    frames.push({ at, line, chars: 0 });
    at += PROMPT_MS;
    for (let chars = 1; chars <= text.length; chars += 1) {
      frames.push({ at, line, chars });
      // A short hesitation between words reads as typing rather than as a progress bar.
      at += text[chars - 1] === " " ? CHAR_MS * 3 : CHAR_MS;
    }
    at += AFTER_COMMAND_MS;
  });
  return frames;
}

/**
 * Terminal content that types itself once, when it scrolls into view.
 *
 * The full text is always in the HTML, only transparent until typed: the box never changes size,
 * and search engines and screen readers get the whole example. It shows at once without
 * JavaScript or when the visitor prefers reduced motion (see `.gf-typed` in home.css).
 */
export function TypedTerminal({ lines, onDone }: { lines: TerminalLine[]; /** Typed to the end; not called with reduced motion. */ onDone?: () => void }) {
  const ref = useRef<HTMLPreElement>(null);
  const frames = useMemo(() => buildFrames(lines), [lines]);
  /** null until the animation starts, then an index into `frames`. */
  const [step, setStep] = useState<number | null>(null);
  const [hydrated, setHydrated] = useState(false);
  const finished = useEffectEvent(() => onDone?.());

  useEffect(() => {
    const last = frames.length - 1;
    setHydrated(true);
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      setStep(last);
      return;
    }

    let raf = 0;
    const play = () => {
      const start = performance.now();
      let current = -1;
      const tick = (now: number) => {
        let next = current;
        while (next < last && frames[next + 1].at <= now - start) next += 1;
        if (next !== current) {
          current = next;
          setStep(current);
        }
        if (current < last) raf = requestAnimationFrame(tick);
        else finished();
      };
      raf = requestAnimationFrame(tick);
    };

    const observer = new IntersectionObserver(
      ([entry]) => {
        if (!entry.isIntersecting) return;
        observer.disconnect();
        play();
      },
      { threshold: 0.4 },
    );
    if (ref.current) observer.observe(ref.current);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(raf);
    };
  }, [frames]);

  const frame = step === null ? null : frames[step];
  const state = frame ? (step === frames.length - 1 ? "done" : "typing") : hydrated ? "waiting" : "loading";

  return (
    <pre ref={ref} className="gf-typed" data-state={state}>
      <code>
        {lines.map(({ kind, text = "" }, i) => {
          const started = frame !== null && i <= frame.line;
          const shown = !started ? 0 : i < frame.line ? text.length : frame.chars;
          return (
            <span key={i} className={kind === "cmd" || kind === "blank" ? undefined : `tok-${kind}`}>
              {kind === "cmd" && <span className={started ? "tok-prompt" : "tok-prompt gf-untyped"}>$ </span>}
              {text.slice(0, shown)}
              {frame?.line === i && <span className="gf-caret" aria-hidden />}
              {shown < text.length && <span className="gf-untyped">{text.slice(shown)}</span>}
              {i < lines.length - 1 && "\n"}
            </span>
          );
        })}
      </code>
    </pre>
  );
}
