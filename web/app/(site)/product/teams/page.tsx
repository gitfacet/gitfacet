import type { Metadata } from "next";
import Link from "next/link";
import { ClosingCta, PageHero } from "../../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet for teams — one company repository, a facet for every team",
  description:
    "One Git repository for the whole company. A folder per team, a personal space per person. Everyone clones only what they may read.",
};

const reasons = [
  { label: "Team folders", title: "Each team owns its folder.", text: "Its lead decides who reads and writes." },
  { label: "Personal space", title: "Everyone gets their own.", text: "Drafts and notes no one else can clone." },
  { label: "Plain git", title: "Just a Git server.", text: "Clone, pull, push. Nothing new to learn." },
];

/** /product/teams: use case for human teams sharing one company repository. */
export default function TeamsPage() {
  return (
    <>
      <PageHero
        label="For teams"
        title={
          <>
            <span>One repository for every team,</span>
            <span className="gf-dim">a facet for each person.</span>
          </>
        }
        lead={
          <>
            Everyone clones only what they may read. <Link href="/manifesto">Why we built it →</Link>
          </>
        }
      />

      <section className="gf-section">
        <div className="gf-container">
          <ul className="gf-cards">
            {reasons.map((r) => (
              <li key={r.label}>
                <p className="gf-label">{r.label}</p>
                <h3>{r.title}</h3>
                <p>{r.text}</p>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="setup-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Team folders</p>
            <h2 id="setup-title">One file per folder.</h2>
            <p className="gf-lead">Every change to it is a commit you can review.</p>
          </div>
          <figure className="gf-terminal" aria-label="Example .permissions giving the finance team its folder">
            <figcaption>finance/.permissions</figcaption>
            <pre>
              <code>
                {"version: 2\n"}
                {"grants:\n"}
                {'  "@finance": write\n'}
                {'  "@leadership": read'}
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section className="gf-section" aria-labelledby="personal-title">
        <div className="gf-container gf-split">
          <figure className="gf-terminal" aria-label="A personal folder that only its owner can read">
            <figcaption>users/maya/.permissions</figcaption>
            <pre>
              <code>
                {"version: 2\n"}
                {"inherit: false\n"}
                {"grants:\n"}
                {'  "maya": admin'}
              </code>
            </pre>
          </figure>
          <div>
            <p className="gf-label">Personal space</p>
            <h2 id="personal-title">A folder of your own.</h2>
            <p className="gf-lead">Private drafts, with history. Ready? Move it to your team&apos;s folder.</p>
            <p className="gf-note">Not even repository admins read it, unless the folder lets them in.</p>
          </div>
        </div>
      </section>

      <ClosingCta title="Give each team its folder." text="Connect your repository, add .permissions, invite your team." />
    </>
  );
}
