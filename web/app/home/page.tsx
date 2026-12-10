import type { Metadata } from "next";
import Link from "next/link";
import { auth } from "@clerk/nextjs/server";
import { redirect } from "next/navigation";

export const metadata: Metadata = {
  title: "GitFacet — One Git repository, a facet for every person and every AI agent",
  description:
    "GitFacet adds per-folder permissions to a Git repository. Each person and each AI agent clones only what they may read, history included, with plain git.",
};

const SITE_URL = "https://gitfacet.com";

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
    text: "Everyone signs in once with gfct, then uses plain git. Folders they may not read are not in their clone, nor in its history.",
  },
];

/** The facet mark (see site/brand/README.md): the core of three circles, cut into three facets. */
function Mark({ className }: { className?: string }) {
  return (
    <svg className={className} viewBox="229 226 182 179" aria-hidden focusable="false">
      <path
        className="mark-body"
        d="M 320 232.27 A 190 190 0 0 0 235.36 378.86 A 190 190 0 0 0 404.64 378.86 A 190 190 0 0 0 320 232.27 Z"
      />
      <path className="mark-edge" d="M 320 330 L 320 232.27 M 320 330 L 235.36 378.86 M 320 330 L 404.64 378.86" />
    </svg>
  );
}

/** /home: public home page. Signed-in users go straight to their workspace. */
export default async function HomePage() {
  if ((await auth()).userId) redirect("/");

  return (
    <>
      <header className="gf-header">
        <div className="gf-container">
          <Link className="gf-brandmark" href="/home">
            <Mark className="gf-mark" />
            GitFacet
          </Link>
          <nav className="gf-nav" aria-label="Main">
            <Link href="/docs">Docs</Link>
            <a href={SITE_URL}>About</a>
            <Link href="/sign-in">Sign in</Link>
          </nav>
        </div>
      </header>

      <main>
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
                GitFacet adds per-folder permissions to your Git repositories. Each identity clones only what it may
                read, history and commit messages included, with the <code>git</code> commands it already knows.
              </p>
              <div className="gf-actions">
                <Link className="gf-button gf-button-primary" href="/sign-up">
                  Create a workspace
                </Link>
                <Link className="gf-button" href="/sign-in">
                  Sign in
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
                  <span className="tok-prompt">$ </span>git clone https://git.gitfacet.com/acme/gh/acme-inc/handbook.git
                  {"\n"}
                  <span className="tok-prompt">$ </span>ls handbook
                  {"\n"}
                  <span className="tok-out">finance  product</span>
                </code>
              </pre>
            </figure>
          </div>
        </section>

        <section className="gf-section" aria-labelledby="how-title">
          <div className="gf-container">
            <p className="gf-label">How it works</p>
            <h2 id="how-title">Three steps, then plain git.</h2>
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

        <section className="gf-section gf-section-ink" aria-labelledby="names-title">
          <div className="gf-container gf-names">
            <div>
              <h2 id="names-title">Every repository has an address.</h2>
              <p>
                A workspace lives at <code>/acme</code>. A GitHub repository replicated into it is named after its
                origin, so you always know where it comes from.
              </p>
            </div>
            <dl>
              <div>
                <dt>Workspace</dt>
                <dd>
                  <code>acme</code>
                </dd>
              </div>
              <div>
                <dt>Repository</dt>
                <dd>
                  <code>acme/company</code>
                </dd>
              </div>
              <div>
                <dt>GitHub replica</dt>
                <dd>
                  <code>acme/gh/acme-inc/handbook</code>
                </dd>
              </div>
            </dl>
          </div>
        </section>
      </main>

      <footer className="gf-footer">
        <div className="gf-container">
          <p>© {new Date().getFullYear()} GitFacet</p>
          <p>
            <a href={SITE_URL}>gitfacet.com</a> · <Link href="/docs">Docs</Link> · <a href={`${SITE_URL}/brand`}>Brand</a>
          </p>
        </div>
      </footer>
    </>
  );
}
