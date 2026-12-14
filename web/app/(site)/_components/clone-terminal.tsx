"use client";

import { useEffect, useState } from "react";
import { Bot, Users } from "lucide-react";
import { CastMember, type CharacterId } from "./clone-cast";
import { identities, roleOn, tree, type Identity } from "./facets";
import { TypedTerminal, type TerminalLine } from "./typed-terminal";

/** Who clones, in order, with the brand color of their terminal. */
const CAST: { id: CharacterId; tone: string }[] = [
  { id: "finance", tone: "var(--color-skills)" },
  { id: "product", tone: "var(--color-git)" },
  { id: "bot", tone: "var(--color-auth)" },
];
const identityOf = (id: CharacterId) => identities.find((i) => i.id === id)!;

/** Pause on a finished clone before the next identity takes over. */
const HOLD_MS = 2600;

/** Top-level folders as `ls` prints them: no trailing slash, no dotfiles. */
const folders = tree
  .filter((row) => row.depth === 0 && row.kind === "dir" && !row.name.startsWith("."))
  .map((row) => ({ name: row.name.replace(/\/$/, ""), scope: row.scope }));

/** The command never changes; what `ls` finds depends on the identity's rights (see facets.ts). */
function sessionOf(identity: Identity): TerminalLine[] {
  const names = (visible: boolean) =>
    folders.filter((f) => (roleOn(identity, f.scope) !== null) === visible).map((f) => f.name);
  return [
    { kind: "cmd", text: "git clone https://git.gitfacet.com/acme/gh/acme-inc/company.git" },
    { kind: "cmd", text: "ls company" },
    { kind: "out", text: names(true).join("  ") },
    { kind: "blank" },
    { kind: "comment", text: `# Not in this clone: ${names(false).join(", ")}` },
  ];
}
const SESSIONS = new Map(CAST.map(({ id }) => [id, sessionOf(identityOf(id))]));

/**
 * Hero terminal: the same clone, typed as one identity after another. It goes through the cast
 * once, waits while the mouse or the focus is on it, and stops for good when the visitor picks someone.
 */
export function CloneTerminal() {
  const [index, setIndex] = useState(0);
  const [done, setDone] = useState(false);
  const [held, setHeld] = useState(false);
  const [picked, setPicked] = useState(false);
  const { id, tone } = CAST[index];

  const show = (next: number) => {
    setDone(false);
    setIndex(next);
  };

  useEffect(() => {
    if (!done || held || picked || index === CAST.length - 1) return;
    const timer = setTimeout(() => show(index + 1), HOLD_MS);
    return () => clearTimeout(timer);
  }, [done, held, picked, index]);

  return (
    <div className="gf-clone-stage">
      <CastMember key={id} id={id} />
      <figure
        className="gf-terminal gf-clone"
        style={{ "--tone": tone } as React.CSSProperties}
        aria-label="Example: the same clone gives each identity different folders"
        onPointerEnter={(e) => e.pointerType === "mouse" && setHeld(true)}
        onPointerLeave={() => setHeld(false)}
        onFocus={() => setHeld(true)}
        onBlur={() => setHeld(false)}
      >
        <figcaption role="group" aria-label="Clone as">
          {CAST.map((c, i) => {
            const { principal, kind } = identityOf(c.id);
            const Icon = kind === "human" ? Users : Bot;
            return (
              <button
                key={c.id}
                type="button"
                aria-pressed={i === index}
                onClick={() => {
                  setPicked(true);
                  if (i !== index) show(i);
                }}
              >
                <Icon aria-hidden />
                {principal}
              </button>
            );
          })}
        </figcaption>
        <TypedTerminal key={id} lines={SESSIONS.get(id)!} onDone={() => setDone(true)} />
      </figure>
    </div>
  );
}
