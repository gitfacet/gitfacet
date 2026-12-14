import type { Metadata } from "next";
import { CompareTable } from "../_components/compare-table";
import { ClosingCta } from "../site-chrome";

export const metadata: Metadata = {
  title: "Manifesto — GitFacet",
  description:
    "Text files with history are now the default context for people and agents alike. Git is the right way to track them but has no read permissions.",
};

/** /manifesto: why GitFacet exists, and how it compares with the alternatives. */
export default function ManifestoPage() {
  return (
    <>
      <section className="gf-hero gf-manifesto" aria-labelledby="manifesto-title">
        <div className="gf-container gf-page-hero">
          <p className="gf-label">Manifesto</p>
          <h1 className="gf-manifesto-text" id="manifesto-title">
            <span>Text files with history are now the default context for people and agents alike.</span>
            <span className="gf-dim">Git is the right way to track them but has no read permissions.</span>
            <span className="gf-dim">
              No Git server allows permissions below the repository, so teams split repositories, or hand the job to
              tools that filter too late.
            </span>
            <span>
              Introducing <b className="gf-manifesto-name">GitFacet</b>: a Git server that enforces permissions set in code.
            </span>
          </h1>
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
              people and agents work on plain files from then on.
            </p>
          </div>
          <CompareTable />
        </div>
      </section>

      <ClosingCta
        title="Give everyone their facet."
        text="One repository for the whole company, readable by every team and every AI agent within the exact limits of their permissions."
      />
    </>
  );
}
