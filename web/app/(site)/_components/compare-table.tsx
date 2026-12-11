/** GitFacet compared with the alternatives buyers already use (see docs/design/website-structure.md). */

type Cell = { text: string; good?: boolean };

const columns: { name: string; examples?: string }[] = [
  { name: "GitFacet", examples: "Open source, or hosted" },
  { name: "Wikis", examples: "Notion, Confluence, Slite" },
  { name: "Enterprise AI search", examples: "Glean, Copilot" },
  { name: "Plain Git", examples: "GitHub, GitLab" },
];

const rows: { label: string; compact?: boolean; cells: Cell[] }[] = [
  {
    label: "Where permissions are enforced",
    compact: true,
    cells: [
      { text: "When the clone is cut", good: true },
      { text: "On each page view and API call" },
      { text: "On each query, from copied permissions" },
      { text: "Whole repository only" },
    ],
  },
  {
    label: "Permission granularity",
    compact: true,
    cells: [
      { text: "Folder and file", good: true },
      { text: "Page tree", good: true },
      { text: "Same as each source tool" },
      { text: "Repository" },
    ],
  },
  {
    label: "What an agent receives",
    compact: true,
    cells: [
      { text: "Local files and history it may read", good: true },
      { text: "API or MCP answers, often metered" },
      { text: "Search results, metered" },
      { text: "Everything in the repository" },
    ],
  },
  {
    label: "History and provenance",
    cells: [
      { text: "Full git history, filtered", good: true },
      { text: "Page versions" },
      { text: "None" },
      { text: "Full git history", good: true },
    ],
  },
  {
    label: "How access is reviewed",
    compact: true,
    cells: [
      { text: "Read the .permissions files, diff them", good: true },
      { text: "Page by page in the admin UI" },
      { text: "In each source tool" },
      { text: "Repository collaborators" },
    ],
  },
  {
    label: "Self-hosting",
    cells: [
      { text: "Open-source server", good: true },
      { text: "No (Confluence Data Center aside)" },
      { text: "Rarely" },
      { text: "Yes", good: true },
    ],
  },
  {
    label: "Editing for non-developers",
    cells: [
      { text: "With the AI agent of your choice", good: true },
      { text: "Rich editor", good: true },
      { text: "Not an editor" },
      { text: "Markdown and git" },
    ],
  },
];

/** Green check for a strength, red cross otherwise. The text stays the accessible content. */
function Verdict({ good }: { good: boolean }) {
  return (
    <span className="gf-verdict" data-good={good || undefined}>
      <svg viewBox="0 0 16 16" aria-hidden focusable="false">
        {good ? (
          <path d="M3.5 8.5l3 3 6-7" />
        ) : (
          <path d="M4.5 4.5l7 7M11.5 4.5l-7 7" />
        )}
      </svg>
      <span className="sr-only">{good ? "Strength: " : "Limitation: "}</span>
    </span>
  );
}

export function CompareTable({ compact = false }: { compact?: boolean }) {
  const shown = compact ? rows.filter((r) => r.compact) : rows;
  return (
    <div className="gf-table-scroll">
      <table className="gf-table gf-compare">
        <colgroup>
          <col className="gf-compare-label" />
          {columns.map((c) => (
            <col key={c.name} />
          ))}
        </colgroup>
        <thead>
          <tr>
            <th scope="col">
              <span className="sr-only">Criterion</span>
            </th>
            {columns.map((c, i) => (
              <th key={c.name} scope="col" data-us={i === 0 || undefined}>
                <span className="gf-compare-name">{c.name}</span>
                {c.examples && <span className="gf-compare-examples">{c.examples}</span>}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {shown.map((r) => (
            <tr key={r.label}>
              <th scope="row">{r.label}</th>
              {r.cells.map((c, i) => (
                <td key={i} data-us={i === 0 || undefined}>
                  <span className="gf-compare-cell">
                    <Verdict good={!!c.good} />
                    <span>{c.text}</span>
                  </span>
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
