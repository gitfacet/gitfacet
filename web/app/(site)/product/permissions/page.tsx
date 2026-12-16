import type { Metadata } from "next";
import { FacetViewer } from "../../_components/facet-viewer";
import { ClosingCta, PageHero } from "../../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet permissions — read, write and admin per folder of a Git repository",
  description:
    "A .permissions file in a folder says who may read, write or administer it. Every clone is cut to what its identity may read, history included, and every push is checked.",
};

const roles = [
  { role: "none", text: "The folder is absent from the clone: not in the tree, not in the history. A commit that touched only hidden folders is absent too, message included." },
  { role: "read", text: "Clone and fetch the folder, with its full history." },
  { role: "write", text: "Read, and push changes to files in the folder." },
  { role: "admin", text: "Write, and change the folder's .permissions file: who may read, write or administer it." },
];

const rules = [
  {
    label: "Inheritance",
    title: "Subfolders inherit.",
    text: "Grants apply to every subfolder. A subfolder with inherit: false closes itself off: only its own grants apply below it.",
  },
  {
    label: "Groups",
    title: "Groups live in the repository.",
    text: "@finance lists its members in .org/groups/finance.yaml. @all means any signed-in identity. People and agents are identities alike.",
  },
  {
    label: "Defaults",
    title: "No access by default.",
    text: "An identity that no grant names gets nothing. When several grants name it, the strongest role wins.",
  },
  {
    label: "Changes",
    title: "Effective at the next git operation.",
    text: "Every clone, fetch and push reads the current rules. Remove a grant and the next fetch no longer serves that folder.",
  },
];

const pushChecks = [
  "Every pushed file is checked against the writer's role on its folder",
  "Changing a .permissions file requires admin on that folder, before the push",
  "Nobody can grant themselves a role and use it in the same push",
  "Malformed permission files are refused at push time, never accepted then ignored",
];

/** /product/permissions: the permission model, per folder. */
export default function PermissionsPage() {
  return (
    <>
      <PageHero
        label="Permissions"
        title={
          <>
            <span>Read permissions for Git,</span>
            <span className="gf-dim">per folder.</span>
          </>
        }
        lead="Git grants access to a whole repository or nothing. GitFacet adds a .permissions file to any folder, and cuts every clone to what its identity may read, history included."
      />

      <section className="gf-section" aria-labelledby="file-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">The file</p>
            <h2 id="file-title">Permissions live next to the files.</h2>
            <p className="gf-lead">
              Who may read a folder is written in the folder, changed by commit and reviewed like code. Four roles, each
              including the one below it.
            </p>
            <ul className="gf-checklist">
              {roles.map((r) => (
                <li key={r.role}>
                  <code>{r.role}</code> — {r.text}
                </li>
              ))}
            </ul>
          </div>
          <figure className="gf-terminal" aria-label="Example permission files for the finance folder">
            <figcaption>finance/.permissions · .org/groups/finance.yaml</figcaption>
            <pre>
              <code>
                <span className="tok-comment">{"# finance/.permissions\n"}</span>
                {"version: 2\n"}
                {"grants:\n"}
                {'  "@leadership": read\n'}
                {'  "@finance": write\n'}
                {'  "accounting-bot": read\n\n'}
                <span className="tok-comment">{"# finance/salaries/.permissions\n"}</span>
                {"version: 2\n"}
                {"inherit: false\n"}
                {"grants:\n"}
                {'  "@finance": admin\n\n'}
                <span className="tok-comment">{"# .org/groups/finance.yaml\n"}</span>
                {"version: 1\n"}
                {"members: [alice, bob]"}
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="rules-title">
        <div className="gf-container">
          <p className="gf-label">Rules</p>
          <h2 id="rules-title">Four rules, no exceptions.</h2>
          <ul className="gf-cards gf-cards-4">
            {rules.map((r) => (
              <li key={r.label}>
                <p className="gf-label">{r.label}</p>
                <h3>{r.title}</h3>
                <p>{r.text}</p>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <section className="gf-section" aria-labelledby="facets-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">Reading</p>
              <h2 id="facets-title">Each clone is cut to its reader.</h2>
            </div>
            <p className="gf-lead">
              Pick who clones. The tree and the commit log are filtered together: whatever an identity may not read is
              never sent to it.
            </p>
          </div>
          <FacetViewer />
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="push-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Writing</p>
            <h2 id="push-title">Every push is checked.</h2>
            <p className="gf-lead">
              Write access is checked folder by folder, against the rules as they stood before the push.
            </p>
          </div>
          <ul className="gf-checklist">
            {pushChecks.map((c) => (
              <li key={c}>{c}</li>
            ))}
          </ul>
        </div>
      </section>

      <ClosingCta
        title="Write your first .permissions file."
        text="Connect a repository from your Git host, add a .permissions file to one folder, and clone it as someone else."
      />
    </>
  );
}
