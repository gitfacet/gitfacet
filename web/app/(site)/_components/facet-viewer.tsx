"use client";

import { useState } from "react";
import {
  commits,
  commitVisibleTo,
  facetHash,
  folders,
  identities,
  roleOn,
  scopeLabel,
  tree,
  upstreamHash,
  type IdentityId,
} from "./facets";

/** "1 repository → N facets" viewer: pick who clones, see what their clone contains. */
export function FacetViewer() {
  const [selected, setSelected] = useState<IdentityId>("finance");
  const identity = identities.find((i) => i.id === selected)!;
  const visible = (scope: string) => roleOn(identity, scope) !== null;
  const visibleFolders = folders.filter((f) => visible(f.scope)).length;
  const visibleCommits = commits.filter((c) => commitVisibleTo(c, identity)).length;

  return (
    <div className="gf-fv">
      <fieldset className="gf-fv-ids">
        <legend className="gf-label">Who clones the repository?</legend>
        <div className="gf-fv-id-list">
          {identities.map((i) => (
            <label key={i.id} className="gf-fv-id" data-active={i.id === selected || undefined}>
              <input
                type="radio"
                name="gf-fv-identity"
                value={i.id}
                checked={i.id === selected}
                onChange={() => setSelected(i.id)}
              />
              <span className="gf-fv-id-name">{i.principal}</span>
              <span className="gf-fv-id-kind">{i.kind}</span>
            </label>
          ))}
        </div>
      </fieldset>

      <div className="gf-fv-stage">
        <section className="gf-fv-col" aria-labelledby="gf-fv-source">
          <p className="gf-label">Upstream repository · complete</p>
          <h3 id="gf-fv-source" className="gf-fv-col-title">acme/company.git</h3>
          <ul className="gf-fv-tree" aria-label="Full repository tree">
            {tree.map((row, idx) => (
              <li
                key={idx}
                className={`gf-fv-row gf-fv-${row.kind}`}
                data-hidden={!visible(row.scope) || undefined}
                style={{ paddingLeft: `${row.depth * 1.25}rem` }}
              >
                <span>{row.name}</span>
                {row.note && <span className="gf-fv-note">{row.note}</span>}
                {!visible(row.scope) && <span className="gf-fv-flag">filtered</span>}
              </li>
            ))}
          </ul>
          <p className="gf-label gf-fv-log-title">git log · {commits.length} commits</p>
          <ol className="gf-fv-log" aria-label="Full commit log">
            {commits.map((c, idx) => (
              <li key={idx} data-hidden={!commitVisibleTo(c, identity) || undefined}>
                <code>{upstreamHash(idx)}</code>
                <span>{c.message}</span>
              </li>
            ))}
          </ol>
        </section>

        <div className="gf-fv-filter" aria-hidden>
          <span>.permissions</span>
        </div>

        <section className="gf-fv-col gf-fv-facet" aria-labelledby="gf-fv-facet">
          <p className="gf-label">Cloned facet · git clone</p>
          <h3 id="gf-fv-facet" className="gf-fv-col-title">What {identity.principal} receives</h3>
          <ul key={`tree-${selected}`} className="gf-fv-tree gf-fv-reveal" aria-label="Facet tree">
            {tree
              .filter((row) => visible(row.scope))
              .map((row, idx) => {
                const role = row.kind === "dir" ? roleOn(identity, row.scope) : null;
                return (
                  <li
                    key={idx}
                    className={`gf-fv-row gf-fv-${row.kind}`}
                    style={{ paddingLeft: `${row.depth * 1.25}rem` }}
                  >
                    <span>{row.name}</span>
                    {role && <span className={`gf-fv-role gf-fv-role-${role}`}>{role}</span>}
                  </li>
                );
              })}
          </ul>
          <p className="gf-label gf-fv-log-title">
            git log · {visibleCommits} of {commits.length} commits
          </p>
          <ol key={`log-${selected}`} className="gf-fv-log gf-fv-reveal" aria-label="Facet commit log">
            {commits.map((c, idx) =>
              commitVisibleTo(c, identity) ? (
                <li key={idx}>
                  <code>{facetHash(identity, idx)}</code>
                  <span>{c.message}</span>
                  <span className="gf-fv-tags">
                    {c.scopes.filter(visible).map((s) => (
                      <span key={s}>{scopeLabel(s)}</span>
                    ))}
                  </span>
                </li>
              ) : null,
            )}
          </ol>
          <p className="gf-fv-summary">
            <strong>
              {visibleFolders} of {folders.length} folders.
            </strong>{" "}
            {visibleFolders === folders.length
              ? "The whole repository is visible."
              : "The rest does not exist in this clone: no files, no names, no commits."}
          </p>
        </section>
      </div>
    </div>
  );
}
