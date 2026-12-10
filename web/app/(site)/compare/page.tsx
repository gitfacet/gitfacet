import type { Metadata } from "next";
import { CompareTable } from "../_components/compare-table";
import { ClosingCta, PageHero } from "../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet compared — wikis, enterprise AI search and plain Git",
  description:
    "How GitFacet compares with Notion, Confluence and Slite, with enterprise AI search like Glean and Copilot, and with plain Git repositories.",
};

const fits = [
  {
    label: "Choose GitFacet when",
    items: [
      "Your knowledge already lives in Markdown, or your team is happy to move it there",
      "Agents need local, versioned context, not answers to API calls",
      "Some folders must be invisible to some people and some agents",
      "You want to self-host, or to review access as files",
    ],
  },
  {
    label: "Keep your wiki when",
    items: [
      "Most authors are non-technical and need a rich editor today",
      "You rely on databases, comments and real-time co-editing",
      "Agents only need occasional answers, and API access is enough",
    ],
  },
  {
    label: "Use both",
    items: [
      "Keep the wiki for drafting and discussion",
      "Move the reference knowledge that agents depend on into the repository",
      "Use GitFacet for the folders that need hard boundaries",
    ],
  },
];

/** /compare: GitFacet against the alternatives. */
export default function ComparePage() {
  return (
    <>
      <PageHero
        label="Compare"
        title={
          <>
            <span>Filter at clone time,</span>
            <span className="gf-dim">not at query time.</span>
          </>
        }
        lead="Wikis, AI search and plain Git each solve part of the problem. Here is where GitFacet differs, and where it is not the right tool yet."
      />

      <section className="gf-section">
        <div className="gf-container">
          <CompareTable />
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="fit-title">
        <div className="gf-container">
          <p className="gf-label">Fit</p>
          <h2 id="fit-title">When to choose what.</h2>
          <ul className="gf-cards">
            {fits.map((f) => (
              <li key={f.label}>
                <h3>{f.label}</h3>
                <ul className="gf-checklist">
                  {f.items.map((i) => (
                    <li key={i}>{i}</li>
                  ))}
                </ul>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <ClosingCta
        title="Try it on one repository."
        text="Connect a GitHub repository you already have. Your people and agents keep using git."
      />
    </>
  );
}
