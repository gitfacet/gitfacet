const ZERO = "0".repeat(40);
const pkt = (line: string) => (Buffer.byteLength(line) + 4).toString(16).padStart(4, "0") + line;

function lines(body: Buffer): string[] {
  const out: string[] = [];
  for (let at = 0; at + 4 <= body.length; ) {
    const size = Number.parseInt(body.toString("latin1", at, at + 4), 16);
    if (size === 0) break;
    if (!(size > 4) || at + size > body.length) return [];
    out.push(body.toString("utf8", at + 4, at + size).replace(/\n$/, ""));
    at += size;
  }
  return out;
}

/**
 * Deletes a branch through the gateway's Git endpoint, as the person holding `token`. The gateway
 * decides whether they may delete it, and refuses if the branch is no longer at `tip` in their view.
 * Returns true only when the gateway reports the deletion.
 */
export async function deleteBranch(
  { cloneUrl, token, branch, tip }: { cloneUrl: string; token: string; branch: string; tip: string },
  fetchImpl: typeof fetch = fetch,
): Promise<boolean> {
  if (!/^[0-9a-f]{40}$/.test(tip) || tip === ZERO || !branch || /[\x00-\x20\x7f]/.test(branch)) return false;
  const ref = "refs/heads/" + branch;
  const response = await fetchImpl(cloneUrl + "/git-receive-pack", {
    method: "POST",
    headers: {
      Authorization: "Basic " + Buffer.from("gitfacet-web:" + token).toString("base64"),
      "Content-Type": "application/x-git-receive-pack-request",
      Accept: "application/x-git-receive-pack-result",
    },
    body: pkt(`${tip} ${ZERO} ${ref}\0report-status`) + "0000",
    redirect: "error",
    cache: "no-store",
    signal: AbortSignal.timeout(60_000),
  });
  if (!response.ok) return false;
  const report = lines(Buffer.from(await response.arrayBuffer()));
  return report[0] === "unpack ok" && report.includes("ok " + ref);
}
