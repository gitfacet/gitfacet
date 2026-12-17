import { BookOpen, ChevronRight, FileText, Folder, Lock } from "lucide-react";

type Node = { name: string; kind: "dir" | "doc"; depth: number; current?: boolean; locked?: boolean };

/** The sidebar of alice's reader: what she may read, and folders she may not, closed. */
const TREE: Node[] = [
  { name: "handbook", kind: "dir", depth: 0 },
  { name: "hr", kind: "dir", depth: 0 },
  { name: "onboarding", kind: "dir", depth: 1 },
  { name: "checklist.md", kind: "doc", depth: 2, current: true },
  { name: "policies", kind: "dir", depth: 1 },
  { name: "skills", kind: "dir", depth: 0 },
  { name: "finance", kind: "dir", depth: 0, locked: true },
];

/** Home page, "And humans": a Markdown file as the app's reader shows it, like a page in a wiki. */
export function ReaderPreview() {
  return (
    <figure className="gf-reader" aria-label="Example: hr/onboarding/checklist.md in the GitFacet reader, as alice">
      <figcaption>
        <span className="gf-reader-dots" aria-hidden>
          <i />
          <i />
          <i />
        </span>
        <span className="gf-reader-crumbs">
          acme-inc/company <ChevronRight aria-hidden /> hr <ChevronRight aria-hidden /> onboarding
        </span>
      </figcaption>
      <div className="gf-reader-body">
        <nav className="gf-reader-side" aria-label="Pages alice may read">
          <p>
            <BookOpen aria-hidden /> company
          </p>
          <ul>
            {TREE.map((n) => (
              <li
                key={`${n.depth}-${n.name}`}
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
        <article className="gf-reader-page">
          <span className="gf-reader-icon" aria-hidden>
            <FileText />
          </span>
          <h3>Onboarding checklist</h3>
          <p className="gf-reader-meta">
            <code>hr/onboarding/checklist.md</code> · main @ <code>4f2a9c1</code>
          </p>
          <h4>Day one</h4>
          <ul className="gf-reader-tasks">
            <li data-done>Laptop from the approved list</li>
            <li data-done>Accounts: email, chat, GitFacet</li>
            <li>Lunch with the team</li>
          </ul>
          <blockquote>Questions? Ask in #people, or ask your assistant: it reads this page too.</blockquote>
        </article>
      </div>
    </figure>
  );
}
