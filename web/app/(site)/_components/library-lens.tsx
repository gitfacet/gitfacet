"use client";

import { useEffect, useState } from "react";
import { Folder, FolderOpen, Lock } from "lucide-react";

type Access = "read" | "write";

/** The company library as a folder tree. Each row's id is its path. */
const TREE: { id: string; name: string; depth: number }[] = [
  { id: "company", name: "company", depth: 0 },
  { id: "company/skills", name: "skills", depth: 1 },
  { id: "company/artifacts", name: "artifacts", depth: 1 },
  { id: "hr", name: "hr", depth: 0 },
  { id: "hr/skills", name: "skills", depth: 1 },
  { id: "hr/artifacts", name: "artifacts", depth: 1 },
  // A folder, not a single file: per-file rules are not supported (docs/design/website-structure.md).
  { id: "hr/artifacts/sick-leave", name: "sick-leave policy", depth: 2 },
  { id: "product", name: "product", depth: 0 },
  { id: "support", name: "support", depth: 0 },
  { id: "support/skills", name: "skills", depth: 1 },
];

type Person = {
  id: string;
  name: string;
  role: string;
  /** Where the conversation happens, shown above it: the person's own AI, as a plain label. */
  where: string;
  /** Grants on folders; a folder without one inherits its parent's access. */
  grants: Record<string, Access>;
  question: string;
  answer: string;
  /** Where the answer came from. */
  source: string;
};

/** Who looks at the library: two people in their own AI, and an agent with its own access. */
const PEOPLE: Person[] = [
  {
    id: "alice",
    name: "Alice",
    role: "HR",
    where: "Alice, in Claude",
    grants: { company: "read", hr: "write" },
    question: "What are the salary bands for a new hire?",
    answer: "Junior 45–55k, senior 70–85k. Offers above the band need HR approval.",
    source: "hr › artifacts › salary bands",
  },
  {
    id: "bob",
    name: "Bob",
    role: "Product",
    where: "Bob, in ChatGPT",
    grants: { company: "read", "hr/artifacts/sick-leave": "read", product: "write" },
    question: "What are the salary bands, and how many sick days do I get?",
    answer: "I can't see any salary bands. The sick leave policy gives you 10 paid days a year.",
    source: "hr › artifacts › sick-leave policy",
  },
  {
    id: "bot",
    name: "support-bot",
    role: "Agent",
    where: "support-bot, your own agent",
    grants: { "support/skills": "read" },
    question: "A customer asks for a refund after 40 days.",
    answer: "Past 30 days, offer store credit. I followed the Refund reply skill.",
    source: "support › skills › refund reply",
  },
];

/** A folder's access: its own grant, else its closest parent's. */
function accessOf(person: Person, id: string): Access | null {
  for (let path = id; path; path = path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "") {
    if (person.grants[path]) return person.grants[path];
  }
  return null;
}

/** A locked folder still shows as a path when something inside it is shared. */
function leadsToAccess(person: Person, id: string): boolean {
  return Object.keys(person.grants).some((g) => g.startsWith(id + "/"));
}

const STEP_MS = 4800;

/**
 * Home hero illustration: one folder tree; pick a person and each folder shows what they may do
 * there (read, read and write, or no access), and their own AI answers from the folders they may
 * read. It cycles on its own until a visitor picks someone; with reduced motion it stays on the
 * first person.
 */
export function LibraryLens() {
  const [index, setIndex] = useState(0);
  const [auto, setAuto] = useState(true);

  useEffect(() => {
    if (!auto || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const timer = window.setInterval(() => setIndex((i) => (i + 1) % PEOPLE.length), STEP_MS);
    return () => window.clearInterval(timer);
  }, [auto]);

  const person = PEOPLE[index];
  const pick = (i: number) => {
    setAuto(false);
    setIndex(i);
  };

  return (
    <figure className="gf-lens" aria-label="Example: one company library, seen by different people and their AI">
      <div className="gf-lens-people" role="group" aria-label="Who is looking">
        {PEOPLE.map((p, i) => (
          <button
            key={p.id}
            type="button"
            aria-pressed={i === index}
            className="gf-lens-person"
            data-agent={p.role === "Agent" || undefined}
            onClick={() => pick(i)}
          >
            <span className="gf-lens-avatar" aria-hidden>
              {p.role === "Agent" ? "AI" : p.name[0]}
            </span>
            <span className="gf-lens-who">
              <b>{p.name}</b>
              <span>{p.role}</span>
            </span>
          </button>
        ))}
      </div>

      <ul className="gf-lens-tree" aria-label={`The company library, as ${person.name} sees it`}>
        {TREE.map(({ id, name, depth }) => {
          const access = accessOf(person, id);
          const path = !access && leadsToAccess(person, id);
          // The badge shows where a rule applies: a grant, or a top folder with no access (even when
          // a folder inside it is shared, as the sick leave policy is with Bob).
          const badge = person.grants[id] ?? (depth === 0 && !access ? "none" : null);
          const Icon = access ? FolderOpen : path ? Folder : Lock;
          return (
            <li
              key={id}
              className="gf-lens-row"
              data-state={access ?? (path ? "path" : "none")}
              style={{ paddingLeft: `calc(${depth} * 1.25rem + 0.5rem)` }}
            >
              <Icon size={15} aria-hidden />
              <span className="gf-lens-name">{name}</span>
              {badge && (
                <span className="gf-lens-badge" data-kind={badge}>
                  {badge === "write" ? "Read & write" : badge === "read" ? "Read" : "No access"}
                </span>
              )}
            </li>
          );
        })}
      </ul>

      <div key={person.id} className="gf-lens-chat">
        <p className="gf-lens-chat-label">{person.where}</p>
        <p className="gf-lens-ask">{person.question}</p>
        <p className="gf-lens-answer">
          {person.answer}
          <span className="gf-lens-source">{person.source}</span>
        </p>
      </div>
    </figure>
  );
}
