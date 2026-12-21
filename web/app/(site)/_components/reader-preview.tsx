import { BookOpen, ChevronRight, FileText, Folder, Lock } from "lucide-react";

type Node = { name: string; kind: "dir" | "doc"; depth: number; current?: boolean; locked?: boolean };

/** The sidebar of alice's reader: what she may read, and folders she may not, closed. */
const ONBOARDING_TREE: Node[] = [
  { name: "handbook", kind: "dir", depth: 0 },
  { name: "hr", kind: "dir", depth: 0 },
  { name: "onboarding", kind: "dir", depth: 1 },
  { name: "checklist.md", kind: "doc", depth: 2, current: true },
  { name: "policies", kind: "dir", depth: 1 },
  { name: "skills", kind: "dir", depth: 0 },
  { name: "finance", kind: "dir", depth: 0, locked: true },
];

/**
 * Alice's tree from the home hero illustration (library-lens.tsx), with the sick leave policy
 * open. The policy is a folder: per-file rules are not supported (docs/design/website-structure.md).
 */
const SICK_LEAVE_TREE: Node[] = [
  { name: "company", kind: "dir", depth: 0 },
  { name: "skills", kind: "dir", depth: 1 },
  { name: "artifacts", kind: "dir", depth: 1 },
  { name: "hr", kind: "dir", depth: 0 },
  { name: "skills", kind: "dir", depth: 1 },
  { name: "artifacts", kind: "dir", depth: 1 },
  { name: "sick-leave", kind: "dir", depth: 2 },
  { name: "policy.md", kind: "doc", depth: 3, current: true },
  { name: "product", kind: "dir", depth: 0, locked: true },
  { name: "support", kind: "dir", depth: 0, locked: true },
];

/**
 * A Markdown file as the app's reader shows it, like a page in a wiki. "onboarding" (the
 * developer page) opens hr/onboarding/checklist.md; "sick-leave" (the home page) opens the sick
 * leave policy in alice's tree from the hero.
 */
export function ReaderPreview({ page = "onboarding" }: { page?: "onboarding" | "sick-leave" }) {
  const sickLeave = page === "sick-leave";
  const tree = sickLeave ? SICK_LEAVE_TREE : ONBOARDING_TREE;
  const path = sickLeave ? "hr/artifacts/sick-leave/policy.md" : "hr/onboarding/checklist.md";
  return (
    <figure className="gf-reader" aria-label={`Example: ${path} in the GitFacet reader, as alice`}>
      <figcaption>
        <span className="gf-reader-dots" aria-hidden>
          <i />
          <i />
          <i />
        </span>
        <span className="gf-reader-crumbs">
          acme-inc/company <ChevronRight aria-hidden /> hr <ChevronRight aria-hidden />{" "}
          {sickLeave ? (
            <>
              artifacts <ChevronRight aria-hidden /> sick-leave
            </>
          ) : (
            "onboarding"
          )}
        </span>
      </figcaption>
      <div className="gf-reader-body">
        <nav className="gf-reader-side" aria-label="Pages alice may read">
          <p>
            <BookOpen aria-hidden /> {sickLeave ? "acme-inc" : "company"}
          </p>
          <ul>
            {tree.map((n, i) => (
              <li
                key={`${i}-${n.name}`}
                style={{ "--depth": n.depth } as React.CSSProperties}
                data-current={n.current || undefined}
                data-locked={n.locked || undefined}
              >
                {n.locked ? <Lock aria-hidden /> : n.kind === "dir" ? <Folder aria-hidden /> : <FileText aria-hidden />}
                {n.name}
              </li>
            ))}
          </ul>
        </nav>
        {sickLeave ? (
          <article className="gf-reader-page">
            <span className="gf-reader-icon" aria-hidden>
              <FileText />
            </span>
            <h3>Sick leave policy</h3>
            <p className="gf-reader-meta">
              <code>{path}</code> · main @ <code>9c31e07</code>
            </p>
            <h4>How it works</h4>
            <ul className="gf-reader-points">
              <li>10 paid sick days a year, from your first day.</li>
              <li>Tell your manager before 10am. No doctor&apos;s note for the first 3 days.</li>
              <li>Away longer than a week? Talk to HR.</li>
            </ul>
            <blockquote>Shared with the whole company, while the rest of hr/ stays private.</blockquote>
          </article>
        ) : (
          <article className="gf-reader-page">
            <span className="gf-reader-icon" aria-hidden>
              <FileText />
            </span>
            <h3>Onboarding checklist</h3>
            <p className="gf-reader-meta">
              <code>{path}</code> · main @ <code>4f2a9c1</code>
            </p>
            <h4>Day one</h4>
            <ul className="gf-reader-tasks">
              <li data-done>Laptop from the approved list</li>
              <li data-done>Accounts: email, chat, GitFacet</li>
              <li>Lunch with the team</li>
            </ul>
            <blockquote>Questions? Ask in #people, or ask your assistant: it reads this page too.</blockquote>
          </article>
        )}
      </div>
    </figure>
  );
}
