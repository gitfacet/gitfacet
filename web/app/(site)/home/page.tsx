import type { Metadata } from "next";
import Link from "next/link";
import { auth } from "@clerk/nextjs/server";
import { redirect } from "next/navigation";
import { FacetViewer } from "../_components/facet-viewer";
import { CompareTable } from "../_components/compare-table";
import { ClosingCta, OSS_REPO_URL } from "../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet — One Git repository, a facet for every person and every AI agent",
  description:
    "GitFacet adds per-folder read permissions to a Git repository. Each person and each AI agent clones only what they may read, history included, with plain git.",
};

const useCases = [
  {
    href: "/product/agents",
    label: "For AI agents",
    title: "Context for every agent, cut to its job.",
    text: "Skills, AGENTS.md and docs in one repository. Each coding or ops agent clones only its facet and reads it with grep, diff and blame.",
  },
  {
    href: "/product/knowledge-base",
    label: "Knowledge base",
    title: "One handbook instead of two.",
    text: "Keep public and internal pages in one repository with one history. Publish the public facet as your site, the rest as your intranet.",
  },
  {
    href: "/product/security",
    label: "Security and SOC 2",
    title: "Access you can review as a diff.",
    text: "Who can read a folder is written in the repository. Every change is a commit. Your access review becomes a file, not a spreadsheet.",
  },
];

const guarantees = [
  {
    title: "No leaks, history included",
    text: "A forbidden folder appears neither in the tree, nor in the history, nor in commit messages. What an identity may not read is never sent to it.",
  },
  {
    title: "Every push is checked",
    text: "Write access is checked on every push, folder by folder. Changing a .permissions file requires the admin role on its folder.",
  },
  {
    title: "Open source or hosted",
    text: "Run the server on your own infrastructure, or use the hosted version. Either way, your tools stay the same: git and gfct.",
  },
];

const steps = [
  {
    n: "01",
    title: "Connect GitHub",
    text: "Install the GitFacet app on your GitHub account. Each repository you pick gets a replica in your workspace.",
  },
  {
    n: "02",
    title: "Write .permissions",
    text: "Put a .permissions file in any folder: who may read, write or administer it. The rules live in the repository.",
  },
  {
    n: "03",
    title: "Clone your facet",
    text: "People and agents sign in once with gfct, then use plain git. Folders they may not read are not in their clone, nor in its history.",
  },
];

/** /home: public home page. Signed-in users go straight to their workspace. */
export default async function HomePage({ searchParams }: { searchParams: Promise<{ preview?: string }> }) {
  // In development, /home?preview shows the page to a signed-in user, to iterate on it.
  const preview = process.env.NODE_ENV !== "production" && (await searchParams).preview !== undefined;
  if (!preview && (await auth()).userId) redirect("/");

  return (
    <>
      <section className="gf-hero">
        <div className="gf-container gf-hero-grid">
          <div>
            <ul className="gf-terms" aria-label="The three requirements GitFacet brings together">
              <li className="gf-term-git">Git-based</li>
              <li className="gf-term-skills">Skills</li>
              <li className="gf-term-auth">With authorizations</li>
            </ul>
            <h1>
              <span>One Git repository.</span>
              <span className="gf-dim">A facet for every person and every AI agent.</span>
            </h1>
            <p className="gf-lead">
              Markdown in Git is becoming the company brain that people and agents share. GitFacet adds what it was
              missing: read permissions per folder. Each identity clones only what it may read, history and commit
              messages included, with the <code>git</code> commands it already knows.
            </p>
            <div className="gf-actions">
              <Link className="gf-button gf-button-primary" href="/sign-up">
                Create a workspace
              </Link>
              <Link className="gf-button" href="/product/agents">
                See how agents use it
              </Link>
            </div>
          </div>
          <figure className="gf-terminal" aria-label="Example: a member of finance clones the company repository">
            <figcaption>Terminal · member of @finance</figcaption>
            <pre>
              <code>
                <span className="tok-comment"># Sign in once</span>
                {"\n"}
                <span className="tok-prompt">$ </span>gfct auth login --url https://git.gitfacet.com
                {"\n"}
                <span className="tok-ok">✓ git now uses gfct for this host</span>
                {"\n\n"}
                <span className="tok-comment"># Clone: you receive your facet, not the whole repository</span>
                {"\n"}
                <span className="tok-prompt">$ </span>git clone https://git.gitfacet.com/acme/gh/acme-inc/company.git
                {"\n"}
                <span className="tok-prompt">$ </span>ls company
                {"\n"}
                <span className="tok-out">finance  product</span>
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="facets-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">The facets</p>
              <h2 id="facets-title">One repository in. One facet per identity out.</h2>
            </div>
            <p className="gf-lead">
              Pick who clones. The tree and the commit log are filtered together: whatever an identity may not read
              disappears from its clone entirely.
            </p>
          </div>
          <FacetViewer />
        </div>
      </section>

      <section className="gf-section" aria-labelledby="how-title">
        <div className="gf-container">
          <div className="gf-split">
            <div>
              <p className="gf-label">How it works</p>
              <h2 id="how-title">Permissions live next to the files.</h2>
              <p className="gf-lead">
                A <code>.permissions</code> file in <code>hr/</code> says who may read, write or administer that folder.
                Rules apply to subfolders, and a subfolder can close itself off with <code>inherit: false</code>.
              </p>
            </div>
            <figure className="gf-terminal" aria-label="Example .permissions files for the hr folder and its salaries subfolder">
              <figcaption>hr/.permissions · hr/salaries/.permissions</figcaption>
              <pre>
                <code>
                  <span className="tok-comment">{"# hr/.permissions\n"}</span>
                  {"version: 2\n"}
                  {"grants:\n"}
                  {'  "@all": read\n'}
                  {'  "@hr": write\n'}
                  {'  "@hr-directors": admin\n\n'}
                  <span className="tok-comment">{"# hr/salaries/.permissions: only HR directors\n"}</span>
                  {"version: 2\n"}
                  {"inherit: false\n"}
                  {"grants:\n"}
                  {'  "@hr-directors": admin'}
                </code>
              </pre>
            </figure>
          </div>
          <ol className="gf-steps">
            {steps.map((s) => (
              <li key={s.n}>
                <p className="gf-label">{s.n}</p>
                <h3>{s.title}</h3>
                <p>{s.text}</p>
              </li>
            ))}
          </ol>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="usecases-title">
        <div className="gf-container">
          <p className="gf-label">Use cases</p>
          <h2 id="usecases-title">Start where the boundary hurts most.</h2>
          <ul className="gf-cards gf-cards-links">
            {useCases.map((u) => (
              <li key={u.href}>
                <Link href={u.href}>
                  <p className="gf-label">{u.label}</p>
                  <h3>{u.title}</h3>
                  <p>{u.text}</p>
                  <span className="gf-more">Read more →</span>
                </Link>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <section className="gf-section gf-section-ink" aria-labelledby="security-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label gf-on-ink">Security and audits</p>
            <h2 id="security-title">Bound what an agent can leak. Show the auditor why.</h2>
            <p>
              An agent&apos;s clone holds only its facet, so a poisoned document can only exfiltrate what that agent may
              read anyway. And because permissions are files under review, &quot;who can read finance, and what changed
              this quarter&quot; is a diff you can hand to your SOC 2 auditor.
            </p>
            <div className="gf-actions">
              <Link className="gf-button" href="/product/security">
                Security and SOC 2
              </Link>
            </div>
          </div>
          <figure className="gf-terminal" aria-label="Quarterly access review as a git diff">
            <figcaption>Access review · Q4</figcaption>
            <pre>
              <code>
                <span className="tok-prompt">$ </span>git log --since=2026-10-01 -- &apos;**/.permissions&apos;
                {"\n"}
                <span className="tok-out">a3e2e08 finance: grant read to accounting-bot</span>
                {"\n"}
                <span className="tok-out">7c41b9d hr: remove @contractors</span>
                {"\n\n"}
                <span className="tok-prompt">$ </span>git diff v2026-q3 -- finance/.permissions
                {"\n"}
                {"   grants:\n"}
                {'     "@finance": write\n'}
                <span className="tok-ok">{'+    "accounting-bot": read'}</span>
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section className="gf-section" aria-labelledby="compare-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">Compare</p>
              <h2 id="compare-title">Filter at clone time, not at query time.</h2>
            </div>
            <p className="gf-lead">
              Wikis and AI search check permissions on every request. GitFacet decides once, when the clone is cut, and
              the agent works on plain files from then on.
            </p>
          </div>
          <CompareTable compact />
          <p className="gf-table-more">
            <Link href="/compare">Full comparison →</Link>
          </p>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="guarantees-title">
        <div className="gf-container">
          <p className="gf-label">Guarantees</p>
          <h2 id="guarantees-title">What GitFacet guarantees.</h2>
          <ul className="gf-cards">
            {guarantees.map((g, i) => (
              <li key={g.title}>
                <p className="gf-label">Guarantee {i + 1}</p>
                <h3>{g.title}</h3>
                <p>{g.text}</p>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <ClosingCta
        title="Give everyone their facet."
        text="One repository for the whole company, readable by every team and every AI agent within the exact limits of their permissions."
      />
      <p className="gf-container gf-fineprint">
        Open source: <a href={OSS_REPO_URL}>{OSS_REPO_URL.replace("https://", "")}</a>
      </p>
    </>
  );
}
