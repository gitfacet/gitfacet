import { fetchRunnerDeclarations } from "../gateway-facet.ts";

/** Validate all requested runners before the first provider call. */
export async function sweepKnownRunners(
  request: Parameters<typeof fetchRunnerDeclarations>[0],
  sweep: (repoName: string, declared: string[], historical: boolean) => Promise<void>,
  fetchImpl: typeof fetch = fetch,
) {
  const declarations = await fetchRunnerDeclarations(request, fetchImpl);
  for (const name of request.names) {
    const declared = declarations[name];
    if (declared === "skip") continue;
    await sweep(name, declared ?? [], declared === null);
  }
}
