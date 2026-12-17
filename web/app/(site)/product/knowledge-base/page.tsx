import type { Metadata } from "next";
import { ClosingCta, PageHero } from "../../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet knowledge base — one repository instead of a public and an internal one",
  description:
    "Keep your public handbook and your internal pages in one Git repository with one history. Each reader, and each publishing job, gets only its facet.",
};

const before = [
  "A public handbook repository, and an internal one beside it",
  "Links between the two break, pages drift apart",
  "Moving a page from internal to public means copying it, and losing its history",
  "Confidential teams (HR, finance, legal) keep their pages in yet another tool",
];

const after = [
  "One repository, one history, links that always resolve",
  "Making a page public means moving it to a folder readable by @all",
  "HR, finance and legal folders are absent from everyone else's clone",
  "Each publishing job clones the facet it is allowed to publish",
];

/** /product/knowledge-base: one company knowledge base, handbook and intranet. */
export default function KnowledgeBasePage() {
  return (
    <>
      <PageHero
        label="Knowledge base"
        title={
          <>
            <span>One handbook</span>
            <span className="gf-dim">instead of two.</span>
          </>
        }
        lead="Handbook-first companies run their company from Markdown in Git, then split it in two the day something becomes confidential. GitFacet keeps it in one repository, and gives every reader only the pages they may see."
      />

      <section className="gf-section" aria-labelledby="ba-title">
        <div className="gf-container">
          <h2 id="ba-title" className="sr-only">
            Before and after
          </h2>
          <div className="gf-ba">
            <div>
              <p className="gf-label">Today</p>
              <ul>
                {before.map((b) => (
                  <li key={b}>{b}</li>
                ))}
              </ul>
            </div>
            <div data-after>
              <p className="gf-label">With GitFacet</p>
              <ul>
                {after.map((a) => (
                  <li key={a}>{a}</li>
                ))}
              </ul>
            </div>
          </div>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="layout-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Layout</p>
            <h2 id="layout-title">Folders decide who reads.</h2>
            <p className="gf-lead">
              The root is readable by everyone in the company. Public pages are also readable by the job that publishes
              your website. Confidential folders cut inheritance and name their own readers.
            </p>
          </div>
          <figure className="gf-terminal" aria-label="Example handbook layout">
            <figcaption>handbook/</figcaption>
            <pre>
              <code>
                {".permissions          "}
                <span className="tok-comment"># @all: read</span>
                {"\n"}
                {"public/.permissions   "}
                <span className="tok-comment"># + site-publisher: read</span>
                {"\n"}
                {"public/values.md\n"}
                {"public/how-we-hire.md\n"}
                {"engineering/on-call.md\n"}
                {"hr/.permissions       "}
                <span className="tok-comment"># inherit: false, @hr: write</span>
                {"\n"}
                {"hr/salary-bands.md\n"}
                {"board/.permissions    "}
                <span className="tok-comment"># inherit: false, @leadership: admin</span>
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section className="gf-section" aria-labelledby="publish-title">
        <div className="gf-container gf-split">
          <figure className="gf-terminal" aria-label="Publishing the public facet">
            <figcaption>Website build · site-publisher</figcaption>
            <pre>
              <code>
                <span className="tok-prompt">$ </span>git clone https://git.gitfacet.com/acme/handbook.git
                {"\n"}
                <span className="tok-prompt">$ </span>ls handbook
                {"\n"}
                <span className="tok-out">public</span>
                {"\n"}
                <span className="tok-prompt">$ </span>npm run build -- --root handbook/public
              </code>
            </pre>
          </figure>
          <div>
            <p className="gf-label">Publish</p>
            <h2 id="publish-title">Your website is a facet too.</h2>
            <p className="gf-lead">
              The job that builds your public site clones the repository as its own principal. It receives only the
              public folder, so an internal page can never end up on the website by mistake. Use the static site
              generator you already have.
            </p>
          </div>
        </div>
      </section>

      <ClosingCta
        title="Merge your handbooks back into one."
        text="Put your handbooks in one GitFacet repository, add .permissions files to the confidential folders, and keep a single history from there."
      />
    </>
  );
}
