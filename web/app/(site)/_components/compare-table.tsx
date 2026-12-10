/** GitFacet compared with the alternatives buyers already use (see docs/design/website-structure.md). */

type Cell = { text: string; good?: boolean };

const columns = ["GitFacet", "Wikis (Notion, Confluence, Slite)", "Enterprise AI search (Glean, Copilot)", "Plain Git"];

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
      { text: "Markdown and git: harder today" },
      { text: "Rich editor", good: true },
      { text: "Not an editor" },
      { text: "Markdown and git" },
    ],
  },
];

export function CompareTable({ compact = false }: { compact?: boolean }) {
  const shown = compact ? rows.filter((r) => r.compact) : rows;
  return (
    <div className="gf-table-scroll">
      <table className="gf-table">
        <thead>
          <tr>
            <th scope="col">
              <span className="sr-only">Criterion</span>
            </th>
            {columns.map((c, i) => (
              <th key={c} scope="col" data-us={i === 0 || undefined}>
                {c}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {shown.map((r) => (
            <tr key={r.label}>
              <th scope="row">{r.label}</th>
              {r.cells.map((c, i) => (
                <td key={i} data-us={i === 0 || undefined} data-good={c.good || undefined}>
                  {c.text}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
