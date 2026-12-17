"use client";

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Bot, ChevronDown, Plus } from "lucide-react";
import type { Role } from "@/lib/acl";
import { displayName, PrincipalAvatar, RoleSelect } from "@/components/access";
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger } from "@/components/ui/select";

/** Everyone the folder can be shared with, in the order the file lists them. */
const DIRECTORY = [
  { label: "Groups", principals: ["@all", "@hr", "@hr-directors"] },
  { label: "People", principals: ["alice", "marc"] },
  { label: "Agents", principals: ["agent-onboarding", "agent-payroll"] },
];
/** Same prefix as in lib/identities.ts, which would bring its YAML parser to this public page. */
const SERVICE_PREFIX = "agent-";
const PRINCIPALS = DIRECTORY.flatMap((d) => d.principals);

interface FolderRules {
  inherit: boolean;
  /** No entry: nothing is granted here. */
  grants: Partial<Record<string, Role>>;
}

/** Lines of the file when everyone has a role: reserved, so that the box never resizes. */
const MAX_LINES = 2 + PRINCIPALS.length;

/** Groups are quoted: YAML does not let a plain key start with "@". */
const yamlKey = (principal: string) => (principal.startsWith("@") ? `"${principal}"` : principal);

/**
 * The `.permissions` file of a folder, by line. `grants: {}` is how the format writes "no one".
 * The `version: 2` line of a real file is left out: it says nothing about access.
 */
function fileLines({ inherit, grants }: FolderRules): { id: string; text: string }[] {
  const granted = PRINCIPALS.filter((p) => grants[p]);
  return [
    { id: "inherit", text: `inherit: ${inherit}` },
    { id: "grants", text: granted.length === 0 ? "grants: {}" : "grants:" },
    ...granted.map((p) => ({ id: p, text: `  ${yamlKey(p)}: ${grants[p]}` })),
  ];
}

function PrincipalIcon({ principal }: { principal: string }) {
  if (principal.startsWith(SERVICE_PREFIX))
    return (
      <span className="inline-flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground">
        <Bot className="size-3.5" />
      </span>
    );
  return <PrincipalAvatar principal={principal} className="size-6 text-[11px] [&_svg]:size-3.5" />;
}

/** The app's sharing panel, cut down to a menu. */
function ShareMenu({
  dir,
  rules,
  onChange,
  open,
  onOpenChange,
  demo,
  triggerRef,
}: {
  dir: string;
  rules: FolderRules;
  onChange: (changed: string, next: FolderRules) => void;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Opened by the demo cursor, not by the visitor: leave focus (and the page's scroll) alone. */
  demo: boolean;
  triggerRef: React.RefObject<HTMLButtonElement | null>;
}) {
  /** Keeps the file in view: the menu fits beside the code on a wide screen, above the box on a phone. */
  const [side, setSide] = useState<"top" | "bottom">("bottom");
  useLayoutEffect(() => {
    if (open) setSide(window.innerWidth < 640 ? "top" : "bottom");
  }, [open]);
  const granted = PRINCIPALS.filter((p) => rules.grants[p]);
  const missing = DIRECTORY.map((d) => ({ ...d, principals: d.principals.filter((p) => !rules.grants[p]) })).filter(
    (d) => d.principals.length > 0,
  );
  const setRole = (p: string, role: Role | null) =>
    onChange(p, { ...rules, grants: { ...rules.grants, [p]: role ?? undefined } });

  return (
    <Popover open={open} onOpenChange={onOpenChange}>
      <PopoverTrigger ref={triggerRef} className="gf-pe-share" aria-label={`Share ${dir}/`}>
        Share
        <ChevronDown />
      </PopoverTrigger>
      <PopoverContent side={side} align="end" className="w-76 font-sans" initialFocus={!demo} finalFocus={!demo}>
        <PopoverTitle className="px-2 py-1.5 text-xs text-muted-foreground">Who can access {dir}/</PopoverTitle>
        <ul className="max-h-48 overflow-y-auto">
          {granted.map((p) => (
            <li key={p} className="flex items-center gap-2 rounded-md py-1 pl-2 hover:bg-muted/40">
              <PrincipalIcon principal={p} />
              <span className="min-w-0 flex-1 truncate font-medium">{displayName(p)}</span>
              <RoleSelect role={rules.grants[p]!} onChange={(role) => setRole(p, role)} label={`Access of ${displayName(p)}`} />
            </li>
          ))}
          {granted.length === 0 && <li className="px-2 py-1.5 text-muted-foreground">No one is added on this folder.</li>}
        </ul>
        {missing.length > 0 && (
          <Select
            items={missing.flatMap((d) => d.principals.map((p) => ({ value: p, label: displayName(p) })))}
            value={null}
            onValueChange={(v) => v && setRole(String(v), "read")}
          >
            <SelectTrigger size="sm" className="w-full border-transparent text-muted-foreground shadow-none hover:bg-muted">
              <span className="flex items-center gap-2">
                <Plus className="size-3.5" /> Add people, groups or agents
              </span>
            </SelectTrigger>
            <SelectContent alignItemWithTrigger={false}>
              {missing.map(({ label, principals }) => (
                <SelectGroup key={label}>
                  <SelectLabel>{label}</SelectLabel>
                  {principals.map((p) => (
                    <SelectItem key={p} value={p}>
                      <span className="flex items-center gap-2">
                        <PrincipalIcon principal={p} />
                        {displayName(p)}
                      </span>
                    </SelectItem>
                  ))}
                </SelectGroup>
              ))}
            </SelectContent>
          </Select>
        )}
        <div className="my-1 h-px bg-border" />
        <label className="flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-muted-foreground hover:bg-muted/40">
          <input
            type="checkbox"
            className="size-4 accent-foreground"
            checked={rules.inherit}
            onChange={(e) => onChange("inherit", { ...rules, inherit: e.target.checked })}
          />
          Inherit access from parent folders
        </label>
      </PopoverContent>
    </Popover>
  );
}

const DIR = "hr";
const INITIAL: FolderRules = { inherit: true, grants: { "@all": "read", "@hr": "write", alice: "admin", "agent-onboarding": "read" } };

type Cursor = { phase: "idle" | "start" | "move" | "click" | "gone"; x: number; y: number };

/**
 * Each time the box scrolls into view, a fake cursor moves to "Share" and clicks it, so the menu
 * that writes the file is seen without looking for it. Leaving the box resets it for the next
 * visit. Skipped with reduced motion, and for good as soon as the visitor touches the box.
 */
function useShareDemo(
  box: React.RefObject<HTMLElement | null>,
  trigger: React.RefObject<HTMLElement | null>,
  openMenu: () => void,
  closeMenu: () => void,
) {
  const [cursor, setCursor] = useState<Cursor>({ phase: "idle", x: 0, y: 0 });
  const openRef = useRef(openMenu);
  const closeRef = useRef(closeMenu);
  useEffect(() => {
    openRef.current = openMenu;
    closeRef.current = closeMenu;
  });

  useEffect(() => {
    const el = box.current;
    if (!el || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    let timers: number[] = [];
    const later = (ms: number, f: () => void) => timers.push(window.setTimeout(f, ms));
    const stop = () => {
      timers.forEach(clearTimeout);
      timers = [];
    };
    const play = () => {
      stop();
      const b = el.getBoundingClientRect();
      const t = trigger.current?.getBoundingClientRect();
      if (!t) return;
      // The arrow's tip sits at the cursor's (x, y): aim a little inside the button.
      const target = { x: t.left - b.left + t.width * 0.55, y: t.top - b.top + t.height * 0.6 };
      setCursor({ phase: "start", x: b.width * 0.3, y: b.height * 0.8 });
      later(400, () => setCursor({ phase: "move", ...target }));
      later(1500, () => setCursor({ phase: "click", ...target }));
      later(1700, () => openRef.current());
      later(2300, () => setCursor({ phase: "gone", ...target }));
    };
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry.isIntersecting) {
          play();
        } else {
          // Mostly out of view: close the menu the demo opened and hide the cursor, ready to play again.
          stop();
          closeRef.current();
          setCursor((c) => ({ ...c, phase: "idle" }));
        }
      },
      { threshold: 0.7 },
    );
    const cancel = () => {
      observer.disconnect();
      stop();
      setCursor((c) => (c.phase === "idle" ? c : { ...c, phase: "gone" }));
    };
    observer.observe(el);
    el.addEventListener("pointerdown", cancel, { once: true });
    el.addEventListener("keydown", cancel, { once: true });
    return () => {
      observer.disconnect();
      stop();
      el.removeEventListener("pointerdown", cancel);
      el.removeEventListener("keydown", cancel);
    };
  }, [box, trigger]);

  return cursor;
}

/** Share a folder as in the app, and see the `.permissions` file it writes. */
export function PermissionsEditor() {
  const [rules, setRules] = useState(INITIAL);
  /** Id of the line the last choice wrote: the one to highlight. */
  const [changed, setChanged] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  /** The menu was opened by the demo cursor (focus stays where it is). */
  const [demo, setDemo] = useState(false);
  const box = useRef<HTMLElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const cursor = useShareDemo(
    box,
    trigger,
    () => {
      setDemo(true);
      setOpen(true);
    },
    () => setOpen(false),
  );
  const lines = fileLines(rules);

  // The menu floats above the page: close it once the box has scrolled out of view.
  useEffect(() => {
    if (!open || !box.current) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) setOpen(false);
    });
    observer.observe(box.current);
    return () => observer.disconnect();
  }, [open]);

  return (
    <figure ref={box} className="gf-terminal gf-pe" aria-label={`Example .permissions file for the ${DIR} folder`}>
      <div className="gf-pe-head">
        <span>{DIR}/.permissions</span>
        <ShareMenu
          dir={DIR}
          rules={rules}
          open={open}
          demo={demo}
          triggerRef={trigger}
          onOpenChange={(next) => {
            setOpen(next);
            if (next) setDemo(false);
          }}
          onChange={(id, next) => {
            setChanged(id);
            setRules(next);
          }}
        />
      </div>
      <pre>
        <code>
          {lines.map(({ id, text }) => (
            // The text is part of the key: a changed line is a new element, which replays its highlight.
            <span key={`${id}=${text}`} className={id === changed ? "gf-pe-changed" : undefined}>
              {text}
              {"\n"}
            </span>
          ))}
          {"\n".repeat(MAX_LINES - lines.length)}
        </code>
      </pre>
      {cursor.phase !== "idle" && (
        <span
          className="gf-pe-cursor"
          data-phase={cursor.phase}
          style={{ transform: `translate(${cursor.x}px, ${cursor.y}px)` }}
          aria-hidden
        >
          <svg viewBox="0 0 16 20" focusable="false">
            <path d="M1 1v15.5l4.2-4 2.9 6.6 2.6-1.1-2.9-6.5H14z" />
          </svg>
        </span>
      )}
    </figure>
  );
}
