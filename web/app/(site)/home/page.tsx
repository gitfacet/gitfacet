import type { Metadata } from "next";
import Link from "next/link";
import { currentSession } from "@/lib/server/session";
import { redirect } from "next/navigation";
import { DittoLogo } from "../_components/ditto-logo";
import { CloneTerminal } from "../_components/clone-terminal";
import { FacetViewer } from "../_components/facet-viewer";
import { McpConnector } from "../_components/mcp-connector";
import { PermissionsEditor } from "../_components/permissions-editor";
import { TypedTerminal, type TerminalLine } from "../_components/typed-terminal";
import { BLUEPRINT_URL, ClosingCta } from "../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet — A Git server that enforces permissions per folder, not per repo",
  description:
    "GitFacet adds per-folder read permissions to a Git repository. Each person and each AI agent clones only what they may read, history included, with plain git.",
};


/** The "Trusted by" band under the hero: hidden for now, set to true to show it again. */
const SHOW_TRUSTED_BY = false;

/** Git clients that work with GitFacet unchanged: it is a Git remote like any other. */
const gitClients = ["git", "VS Code", "JetBrains IDEs", "Claude Code", "Codex", "Cursor", "GitHub Actions", "Any CI runner"];

/** "Just a Git server" terminal: an ordinary remote, the usual commands. */
const remoteSession: TerminalLine[] = [
  { kind: "cmd", text: "git remote -v" },
  { kind: "out", text: "origin  https://git.gitfacet.com/acme/company.git" },
  { kind: "cmd", text: "git pull && git push" },
  { kind: "comment", text: "# Same commands, same tools. Permissions apply on the server." },
];

/** Knowledge in, memory out: the two directions of the same repository. */
const knowledgeAndMemory = [
  {
    href: "/product/knowledge-base",
    label: "Knowledge base",
    title: "What your company knows.",
    text: "People curate handbooks, skills and docs. Every person and every agent reads the folders it may read, and nothing else.",
  },
  {
    href: "/product/memory",
    label: "Memory",
    title: "What your agents learn.",
    text: "Agents commit what they learn to their own memory folder. Each push is checked, and every memory is a diff you can review or revert.",
  },
  {
    href: "/product/memory",
    label: "The loop",
    title: "Memory becomes knowledge.",
    text: "A useful lesson moves from an agent's memory into the knowledge base through a commit on main, checked by GitFacet before it is accepted.",
  },
];


/** Why .permissions files beat an admin console. */
const permissionsAsCode = ["Checked before a commit reaches main", "Versioned in git log", "Checked on every push"];

const steps = [
  {
    n: "01",
    title: "Create your workspace",
    text: "Your workspace comes with its own private Git repository, hosted by GitFacet. Clone it and push your files.",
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
  if (!preview && (await currentSession())) redirect("/");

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
              <span>A Git server</span>
              <span className="gf-dim">that enforces permissions per folder, not per repo.</span>
            </h1>
            <p className="gf-lead">
              One repository. Your permissions decide what lands in your clone, for people and AI agents alike.{" "}
              <Link href="/manifesto">Read the manifesto →</Link>
            </p>
            <div className="gf-actions">
              <Link className="gf-button gf-button-primary" href="/request-access">
                Create a workspace
              </Link>
            </div>
          </div>
          <CloneTerminal />
        </div>
      </section>

      {SHOW_TRUSTED_BY && (
        <section className="gf-trusted" aria-label="Trusted by">
          <div className="gf-container">
            <p className="gf-label">Trusted by</p>
            <ul>
              <li>
                <span className="gf-trusted-wordmark">Ovrsea</span>
              </li>
              <li>
                <DittoLogo />
              </li>
            </ul>
          </div>
        </section>
      )}

      <section className="gf-section" aria-labelledby="perms-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Permissions as code</p>
            <h2 id="perms-title">Access rules live in the repo.</h2>
            <p className="gf-lead">
              One <code>.permissions</code> file per folder. Changed like code, reviewed like code.
            </p>
            <ul className="gf-proofs">
              {permissionsAsCode.map((p) => (
                <li key={p}>{p}</li>
              ))}
            </ul>
          </div>
          <PermissionsEditor />
        </div>
      </section>

      <McpConnector />

      <section className="gf-section" aria-labelledby="git-server-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Just a Git server</p>
            <h2 id="git-server-title">If it works with Git, it works with GitFacet.</h2>
            <p className="gf-lead">
              GitFacet speaks the Git protocol over HTTPS. Clone, pull and push as you would with any remote: your
              editor, your agents and your CI keep working as they are. Only what each of them receives changes.
            </p>
            <p className="gf-lead">
              Your repo, your code. It is a standard Git repository: export your code to GitHub, GitLab or any other
              Git server whenever you want, with a plain git clone and push.
            </p>
            <p className="gf-note">
              Sign in once with <code>gfct</code>, which sets up git&apos;s credentials. After that, it is plain git: no
              SDK, no plugin, no sync client.
            </p>
          </div>
          <div>
            <ul className="gf-clients" aria-label="Tools that work with GitFacet as they are">
              {gitClients.map((c) => (
                <li key={c}>{c}</li>
              ))}
            </ul>
            <figure className="gf-terminal" aria-label="GitFacet is an ordinary git remote">
              <figcaption>Any existing clone</figcaption>
              <TypedTerminal lines={remoteSession} />
            </figure>
          </div>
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

      <section className="gf-section" aria-labelledby="memory-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">Knowledge and memory</p>
              <h2 id="memory-title">Knowledge in. Memory out. One repository.</h2>
            </div>
            <p className="gf-lead">
              The same files, history and <code>.permissions</code> hold what your company knows and what your agents
              learn. Only who writes changes.
            </p>
          </div>
          <ul className="gf-cards gf-cards-links">
            {knowledgeAndMemory.map((k) => (
              <li key={k.label}>
                <Link href={k.href}>
                  <p className="gf-label">{k.label}</p>
                  <h3>{k.title}</h3>
                  <p>{k.text}</p>
                  <span className="gf-more">Read more →</span>
                </Link>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="how-title">
        <div className="gf-container">
          <p className="gf-label">How it works</p>
          <h2 id="how-title">Live in three steps.</h2>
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

      <ClosingCta
        title="Give everyone their facet."
        text="One repository for the whole company, readable by every team and every AI agent within the exact limits of their permissions."
      />
      <p className="gf-container gf-fineprint">
        How it works, and what building it takes: <a href={BLUEPRINT_URL}>the blueprint</a>
      </p>
    </>
  );
}
