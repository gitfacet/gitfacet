import type { DiffLine, FileDiff } from "@/lib/line-diff";

/** Changed files as a Git diff. `summary` replaces "One commit, n files". */
export function DiffFiles({ files, summary }: { files: FileDiff[]; summary?: string }) {
  return (
    <section className="space-y-2" aria-label="Changed files">
      <p className="text-xs text-muted-foreground">{summary ?? `One commit, ${files.length} ${files.length === 1 ? "file" : "files"}`}</p>
      {files.map((f) => (
        <div key={f.path} className="overflow-hidden rounded-lg border">
          <p className="flex items-center gap-2 border-b bg-muted/40 px-3 py-1.5 font-mono text-xs break-all">
            {f.from ? `${f.from} → ${f.path}` : f.path}
            {f.from && <span className="rounded bg-sky-500/10 px-1.5 font-sans text-sky-800 dark:text-sky-300">renamed</span>}
            {f.created && <span className="rounded bg-emerald-500/10 px-1.5 font-sans text-emerald-800 dark:text-emerald-300">new file</span>}
          </p>
          <div className="overflow-x-auto">
            <div className="w-fit min-w-full py-1 font-mono text-xs leading-5">
              {f.lines.map((l, i) => (
                <Line key={i} {...l} />
              ))}
            </div>
          </div>
          {!!f.hidden && (
            <p className="border-t px-3 py-1.5 text-xs text-muted-foreground">
              {f.hidden} existing {f.hidden === 1 ? "line is" : "lines are"} also rewritten (format only). You&apos;ll see {f.hidden === 1 ? "it" : "them"} in the commit once you have access.
            </p>
          )}
        </div>
      ))}
    </section>
  );
}

function Line({ kind, text }: DiffLine) {
  if (kind === "gap") return <div className="px-3 text-muted-foreground select-none">⋯</div>;
  const tone = kind === "del" ? "bg-red-500/10 text-red-800 dark:text-red-300" : kind === "add" ? "bg-emerald-500/10 text-emerald-800 dark:text-emerald-300" : "text-muted-foreground";
  return (
    <div className={`px-3 whitespace-pre ${tone}`}>
      <span className="inline-block w-4 select-none">{kind === "del" ? "-" : kind === "add" ? "+" : ""}</span>
      {text}
    </div>
  );
}
