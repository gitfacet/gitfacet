import { diffLines } from "./pull-diff.ts";
import { z } from "zod";
import { ACTIVE_STATES, HISTORY_STATES, PULL_PAGE, PullError, stale, type Evidence, type Patch, type Pull, type PullFilter, type Snapshot, type pullStore } from "./pull-store.ts";

const text = z
  .string()
  .trim()
  .min(1)
  .max(32768)
  .refine((v) => !v.includes("\0"));
const branch = z.string().min(1).max(255);
const revision = z.uuid();
const title = text.pipe(z.string().max(256));
const description = z.string().max(32768).refine((v) => !v.includes("\0"));
const identity = z.string().trim().min(1).max(320).refine((v) => !v.includes("\0"));
// Metadata does not depend on the reviewed diff: the revision is optional there, checked when sent.
const metadata = { revision: revision.optional() };
export const pullCommands = z.discriminatedUnion("action", [
  z.strictObject({
    action: z.literal("create"),
    source: branch,
    target: branch.optional(),
    title,
    description: description.default(""),
    draft: z.boolean().default(false),
  }),
  z.strictObject({
    action: z.literal("list"),
    q: z.string().max(256).default(""),
    state: z.enum(["open", "closed", "merged", "pending"]).optional(),
    before: z.coerce.number().int().positive().optional(),
    author: identity.optional(),
    reviewer: identity.optional(),
    // Query strings carry text, the CLI and MCP send booleans.
    draft: z.union([z.boolean(), z.enum(["true", "false"]).transform((v) => v === "true")]).optional(),
  }),
  z.strictObject({ action: z.enum(["view", "comments", "reviews", "diff", "checks"]) }),
  z.strictObject({
    action: z.literal("comment"),
    revision,
    body: text,
    path: z.string().max(4096).optional(),
    side: z.enum(["old", "new"]).optional(),
    line: z.number().int().positive().optional(),
    parent_comment_id: z.uuid().optional(),
  }),
  z.strictObject({ action: z.enum(["resolve", "unresolve"]), comment_id: z.uuid(), ...metadata }),
  z.strictObject({ action: z.enum(["ready", "convert_to_draft"]), ...metadata }),
  z.strictObject({ action: z.enum(["request_reviewer", "remove_reviewer"]), reviewer: identity, ...metadata }),
  z.strictObject({ action: z.literal("edit"), title: title.optional(), description: description.optional(), ...metadata }),
  z.strictObject({
    action: z.literal("review"),
    revision,
    body: text.optional(),
    opinion: z.enum(["approve", "comment", "request_changes"]),
  }),
  z.strictObject({ action: z.literal("close"), revision }),
  z.strictObject({
    action: z.literal("merge"),
    revision,
    strategy: z.enum(["merge", "squash", "rebase"]),
    operation: z.uuid(),
    delete_source_branch: z.boolean().default(false),
  }),
]);
const readActions = new Set(["list", "view", "comments", "reviews", "diff", "checks"]);
/** Anything that is not a known read counts as a write (write quota, write scope). */
export const isPullWrite = (action: unknown) => typeof action !== "string" || !readActions.has(action);

export type Actor = { iss: string; sub: string; emails: string[] };
type Compare = (items: unknown[]) => Promise<unknown[]>;
/** Resolves a user ID or a verified email of a workspace member, with comparisons run as that person. */
export type ReviewerResolver = (identity: string) => Promise<{ sub: string; compare: Compare } | null>;
export type SourceBranches = {
  /** The branch tip in the caller's own view, or null when they cannot see it. */
  tip: (branch: string) => Promise<string | null>;
  /** Deletes the branch with the caller's rights, only while it is still at `tip`. */
  remove: (branch: string, tip: string) => Promise<boolean>;
};
export type PullCollaboration = { reviewer?: ReviewerResolver; branches?: SourceBranches };
type Store = ReturnType<typeof pullStore>;
type Result = Snapshot & { merged?: boolean; intended?: string; outcome?: "refused" | "merged" | "pending"; commits?: string[]; commits_truncated?: boolean };
const missing = (): never => {
  throw new PullError();
};
const invalid = (): never => {
  throw new PullError(400, "invalid_request");
};

function anchor(patch: Patch, path: string, side: "old" | "new", line: number) {
  return patch.some((file) => file.path === path && diffLines(file.diff).some((l) => l[side] === line));
}

const storedEvidenceSchema = z.object({
  base: z.string().min(1),
  head: z.string().min(1),
  target: z.string().min(1),
  images: z.record(
    z.string().min(1),
    z
      .array(
        z
          .string()
          .min(1)
          .refine((p) => !p.includes("\0")),
      )
      .min(1),
  ),
});

// The gateway authorizes retained images by (main frontier, path). Union
// duplicates across revisions without ever dropping a unique requirement.
function comparison(p: Pull, inputs?: Evidence) {
  if (
    typeof p.source !== "string" ||
    !p.source.length ||
    typeof p.target !== "string" ||
    !p.target.length ||
    (p.intended !== undefined && p.intended !== null && typeof p.intended !== "string") ||
    !Array.isArray(p.history) ||
    !p.history.length
  )
    return null;
  const parsedCurrent = storedEvidenceSchema.safeParse(p.evidence);
  if (!parsedCurrent.success || !Object.keys(parsedCurrent.data.images).length) return null;
  const current = parsedCurrent.data;
  const images = new Map<string, Set<string>>();
  const history = inputs ? [...p.history, inputs] : p.history;
  for (const old of history) {
    const parsedOld = storedEvidenceSchema.safeParse(old);
    if (!parsedOld.success) return null;
    const entries = Object.entries(parsedOld.data.images);
    if (!entries.length) return null;
    for (const [at, paths] of entries) {
      const merged = images.get(at) ?? new Set<string>();
      for (const path of paths) merged.add(path);
      images.set(at, merged);
    }
  }
  const scope = Object.fromEntries(Array.from(images, ([at, paths]) => [at, Array.from(paths)]));
  return {
    source: p.source,
    target: p.target,
    history: [{ base: current.base, head: current.head, target: current.target, images: scope }],
    expected: { base: current.base, head: current.head, target: current.target, images: current.images },
    frozen: p.state !== "open",
    intended: p.intended ?? undefined,
  };
}
async function batch(compare: Compare, items: unknown[]) {
  const results: (Result | null)[] = new Array(items.length).fill(null);
  let chunk: unknown[] = [],
    indices: number[] = [],
    bytes = 0;
  async function flush() {
    const rows = await compare(chunk);
    if (!Array.isArray(rows) || rows.length !== chunk.length) throw new Error("comparison unavailable");
    for (const [i, row] of rows.entries()) results[indices[i]] = row as Result | null;
    chunk = [];
    indices = [];
    bytes = 0;
  }
  for (const [index, item] of items.entries()) {
    if (item === null) continue;
    // Leave room for the signed caller envelope under the 4 MiB gateway limit.
    const size = Buffer.byteLength(JSON.stringify(item));
    if (size > 3 * 1024 * 1024) continue;
    if (chunk.length && (chunk.length >= 16 || bytes + size > 3 * 1024 * 1024)) await flush();
    chunk.push(item);
    indices.push(index);
    bytes += size;
  }
  if (chunk.length) await flush();
  return results;
}

/** Lists that include history count visible matches up to here, so that a page never needs all of it. */
export const MAX_LIST_TOTAL = 100;
const HISTORY_BATCH = 64;
const zero = "0".repeat(40);
const nowhere = { base: zero, head: zero, target: zero, images: { [zero]: ["-"] } };

export type PullCiDispatch = (input: { prNumber: number; headSha: string; triggerIdentity: string; explicitApproval: boolean; changedPaths: string[]; sourceBranch: string; unmergedCommits: string[]; unmergedCommitsTruncated?: boolean }) => Promise<void>;
export const DEFAULT_PROTECTED_PATH_PATTERNS = [
  ".github/**",
  ".org/**",
  "AGENTS.md",
  "**/AGENTS.md",
  "CLAUDE.md",
  "**/CLAUDE.md",
  ".claude/**",
  "**/.claude/**",
  "skills/**",
  "**/skills/**",
  ".agents/skills/**",
  "**/.agents/skills/**",
  "SKILL.md",
  "**/SKILL.md",
] as const;
export const MAX_PROTECTED_PATH_PATTERNS = 128;
export const MAX_PROTECTED_PATH_PATTERN_LENGTH = 1024;
export const protectedPathPatternsSchema = z
  .array(z.string().min(1).max(MAX_PROTECTED_PATH_PATTERN_LENGTH).refine((value) => !value.includes("\0")))
  .max(MAX_PROTECTED_PATH_PATTERNS);
export const MAX_REQUIRED_APPROVALS = 5;
export const MAX_REQUIRED_CHECKS = 20;
export const requiredChecksSchema = z
  .array(z.string().regex(/^[a-zA-Z0-9._:/-]{1,64}$/))
  .max(MAX_REQUIRED_CHECKS)
  .refine((names) => new Set(names).size === names.length, "duplicate check name");
// The last four rules cover every pull request of the repository. The approval and CI booleans only
// cover protected paths. Policies saved before the last four existed parse with them turned off.
export const mergeProtectionPolicySchema = z.strictObject({
  enabled: z.boolean(),
  protectedPaths: protectedPathPatternsSchema,
  requireThirdPartyApproval: z.boolean(),
  requireGreenCi: z.boolean(),
  requiredApprovals: z.number().int().min(0).max(MAX_REQUIRED_APPROVALS).default(0),
  requireResolvedThreads: z.boolean().default(false),
  requiredChecks: requiredChecksSchema.default([]),
  requirePullRequestOnDefaultBranch: z.boolean().default(false),
});
export type MergeProtectionPolicy = z.infer<typeof mergeProtectionPolicySchema>;
export type MergeProtectionInput = z.input<typeof mergeProtectionPolicySchema>;
const hasRepositoryRule = (value: Partial<MergeProtectionPolicy>) =>
  Boolean(
    value.requiredApprovals ||
      value.requireResolvedThreads ||
      value.requiredChecks?.length ||
      value.requirePullRequestOnDefaultBranch,
  );
/** An enabled policy must protect something: a path, or the whole repository through another rule. */
export const hasProtectedPathWhenEnabled = (value: Partial<MergeProtectionPolicy> & { enabled: boolean; protectedPaths: string[] }) =>
  !value.enabled || value.protectedPaths.length > 0 || hasRepositoryRule(value);
export const DEFAULT_MERGE_PROTECTION_POLICY: MergeProtectionPolicy = {
  enabled: false,
  protectedPaths: [...DEFAULT_PROTECTED_PATH_PATTERNS],
  requireThirdPartyApproval: true,
  requireGreenCi: true,
  requiredApprovals: 0,
  requireResolvedThreads: false,
  requiredChecks: [],
  requirePullRequestOnDefaultBranch: false,
};
export type MergeProtectionResolver = MergeProtectionInput | ((p: Pull) => Promise<MergeProtectionInput | null>);

const normalizeProtectedPath = (value: string) => {
  if (value.includes("\0")) return null;
  let normalized = value.normalize("NFC").toLocaleLowerCase("und");
  normalized = normalized.split("/").filter((segment) => segment !== "" && segment !== ".").join("/");
  return normalized;
};

// Match a single path segment without constructing a regular expression.
function protectedSegmentMatches(pattern: string, value: string) {
  let p = 0;
  let v = 0;
  let star = -1;
  let retry = 0;
  while (v < value.length) {
    // The wildcard comes first: a literal "*" in the file name must not consume it.
    if (p < pattern.length && pattern[p] === "*") {
      star = p++;
      retry = v;
    } else if (p < pattern.length && pattern[p] === value[v]) {
      p++;
      v++;
    } else if (star >= 0) {
      p = star + 1;
      v = ++retry;
    } else {
      return false;
    }
  }
  while (p < pattern.length && pattern[p] === "*") p++;
  return p === pattern.length;
}

function protectedPathMatches(pattern: string, path: string) {
  const patternParts = pattern.split("/");
  const pathParts = path.split("/");
  const table = Array.from({ length: patternParts.length + 1 }, () => new Array<boolean>(pathParts.length + 1).fill(false));
  table[0][0] = true;
  for (let i = 0; i <= patternParts.length; i++) {
    for (let j = 0; j <= pathParts.length; j++) {
      if (!table[i][j] || i === patternParts.length) continue;
      if (patternParts[i] === "**") {
        table[i + 1][j] = true;
        if (j < pathParts.length) table[i][j + 1] = true;
      } else if (j < pathParts.length && protectedSegmentMatches(patternParts[i], pathParts[j])) {
        table[i + 1][j + 1] = true;
      }
    }
  }
  return table[patternParts.length][pathParts.length];
}

export function matchesProtectedPath(path: string, patterns: readonly string[] = DEFAULT_PROTECTED_PATH_PATTERNS) {
  const normalizedPath = normalizeProtectedPath(path);
  // Any unclassifiable path (NUL, empty, oversized) fails closed as protected.
  if (!normalizedPath || normalizedPath.length > MAX_PROTECTED_PATH_PATTERN_LENGTH * 4) return true;
  // An unnormalized traversal path is unsafe to classify as unprotected.
  if (normalizedPath.split("/").some((segment) => segment === "..")) return true;
  return patterns.slice(0, MAX_PROTECTED_PATH_PATTERNS).some((pattern) => {
    const normalizedPattern = normalizeProtectedPath(pattern);
    return normalizedPattern !== null && normalizedPattern.length <= MAX_PROTECTED_PATH_PATTERN_LENGTH && protectedPathMatches(normalizedPattern, normalizedPath);
  });
}

function runAttestsEvidence(runInputs: unknown, current: Evidence) {
  const parsedInputs = storedEvidenceSchema.safeParse(runInputs);
  if (!parsedInputs.success || !Object.keys(parsedInputs.data.images).length) return false;
  const inputs = parsedInputs.data;
  if (inputs.base !== current.base || inputs.head !== current.head || inputs.target !== current.target) return false;
  for (const [at, paths] of Object.entries(current.images)) {
    const attested = new Set(inputs.images[at]);
    if (!paths.every((path) => attested.has(path))) return false;
  }
  return true;
}

async function enforceMergeProtection(store: Store, p: Pull, resolver: MergeProtectionResolver | undefined) {
  if (!resolver) return;
  const supplied = typeof resolver === "function" ? await resolver(p) : resolver;
  if (!supplied) return;
  const parsed = mergeProtectionPolicySchema.safeParse(supplied);
  if (!parsed.success || !hasProtectedPathWhenEnabled(parsed.data)) throw new PullError(500, "merge_protection_invalid");
  const policy = parsed.data;
  if (!policy.enabled) return;
  const patch = await store.patch(p);
  const protectedPath = patch.some((file) => matchesProtectedPath(file.path, policy.protectedPaths));
  const thirdParty = protectedPath && policy.requireThirdPartyApproval;
  if (thirdParty || policy.requiredApprovals > 0 || policy.requireResolvedThreads) {
    const { feedback } = await store.detail(p);
    const { approvals, changesRequested } = currentOpinions(p, feedback);
    if (thirdParty && (!approvals || changesRequested)) throw new PullError(409, "protected_path_approval_required");
    if (policy.requiredApprovals > 0) {
      if (changesRequested) throw new PullError(409, "changes_requested");
      if (approvals < policy.requiredApprovals) throw new PullError(409, "required_approvals_missing");
    }
    // Threads from earlier revisions still count: a new push does not answer a question.
    if (policy.requireResolvedThreads && feedback.some((f) => f.path && !f.parent_comment_id && !f.resolved_at))
      throw new PullError(409, "unresolved_threads");
  }
  const greenCi = protectedPath && policy.requireGreenCi;
  if (greenCi || policy.requiredChecks.length) {
    const evidence = storedEvidenceSchema.safeParse(p.evidence);
    const current = evidence.success && Object.keys(evidence.data.images).length ? evidence.data : null;
    const runs = await store.runs(p);
    const attested = (run: (typeof runs)[number]) =>
      current !== null && run.state === "completed" && runAttestsEvidence(run.inputs, current);
    if (
      greenCi &&
      !(
        runs.every((run) => attested(run) && (run.conclusion === "success" || run.conclusion === "skipped")) &&
        runs.some((run) => run.conclusion === "success")
      )
    )
      throw new PullError(409, "protected_path_ci_required");
    for (const name of policy.requiredChecks) {
      // Runs come oldest first: a new run of the same check replaces the earlier result.
      const latest = runs.findLast((run) => run.name === name);
      if (!latest || !attested(latest) || latest.conclusion !== "success")
        throw new PullError(409, "required_checks_missing");
    }
  }
}

type Feedback = Awaited<ReturnType<Store["detail"]>>["feedback"][number];
/** Latest opinion of each person on the current revision. The opener and machines never approve. */
function currentOpinions(p: Pull, feedback: Feedback[]) {
  const latest = new Map<string, string>();
  for (const f of feedback) {
    if (f.revision === p.revision && (f.opinion === "approve" || f.opinion === "request_changes"))
      latest.set(f.author, f.opinion);
  }
  const opinions = Array.from(latest);
  return {
    approvals: opinions.filter(([author, o]) => o === "approve" && author !== p.opener && !author.startsWith("mch_")).length,
    changesRequested: opinions.some(([, o]) => o === "request_changes"),
  };
}

export function pullService(store: Store, actor: Actor, defaultBranch: string, compare: Compare, dispatchCi?: PullCiDispatch, mergeProtection?: MergeProtectionResolver, { reviewer, branches }: PullCollaboration = {}) {
  async function authorized(candidates: Pull[]) {
    const results = await batch(
      compare,
      candidates.map((p) => comparison(p)),
    );
    const visible = new Map<number, { p: Pull; writable: boolean }>();
    for (const [index, p] of candidates.entries()) {
      const snap = results[index];
      if (!snap || (p.state !== "open" && typeof snap.merged !== "boolean")) continue;
      if (p.state === "pending" && p.intended && snap.merged) {
        await store.finish(p, p.intended, "merged");
        p.state = "merged";
      }
      if (p.state === "open") {
        if (!snap.evidence) continue;
        if (snap.patch.length) {
          const next = await store.advance(p, snap);
          if (next === null) continue;
          p.revision = next;
          p.evidence = snap.evidence;
          p.history.push(snap.evidence);
        }
      }
      visible.set(p.number, { p, writable: snap.writable === true });
    }
    return visible;
  }
  async function find(number: number) {
    const rows = await store.candidates({ number });
    // An unknown number goes through the gateway too, which denies it like a hidden one. The gateway
    // stops at the first missing proof, so a hidden request can still run a few more ancestry checks.
    if (!rows.length)
      await batch(compare, [{ source: defaultBranch, target: defaultBranch, history: [nowhere], expected: nowhere, frozen: true }]);
    return (await authorized(rows)).get(number);
  }
  // Active requests are bounded by the repository cap, history is not: walk it from the newest and
  // stop once the page and its count are settled. Only visible matches may end the walk early.
  // Otherwise the page, the count or the cursor would tell something about hidden requests.
  async function list(filter: PullFilter) {
    const active = await authorized(await store.candidates({ states: ACTIVE_STATES }));
    const page = async (allowed: typeof active) => store.list(Array.from(allowed.values(), (v) => v.p), filter);
    let { items, total } = await page(active);
    const walks = filter.state !== "open" && filter.state !== "pending";
    let more = walks;
    let before = filter.before;
    while (more && (total < MAX_LIST_TOTAL || items[PULL_PAGE - 1].number < (before ?? Infinity))) {
      const rows = await store.candidates({ states: HISTORY_STATES, before, limit: HISTORY_BATCH });
      more = rows.length === HISTORY_BATCH;
      before = rows.at(-1)?.number;
      // A request that was active above may have closed since: count it once.
      const older = await page(await authorized(rows.filter((p) => !active.has(p.number))));
      items = [...items, ...older.items].sort((a, b) => b.number - a.number).slice(0, PULL_PAGE);
      total += older.total;
    }
    return {
      items,
      total: walks ? Math.min(total, MAX_LIST_TOTAL) : total,
      before: total > items.length ? (items[items.length - 1].number as number) : null,
    };
  }
  async function checks(p: Pull) {
    const runs = await store.runs(p);
    const authorized = await batch(
      compare,
      runs.map((run) => {
        const item = comparison(p, run.inputs);
        return item ? { ...item, frozen: true } : null;
      }),
    );
    return runs.flatMap(({ name, state, conclusion, created_at }, i) =>
      typeof authorized[i]?.merged === "boolean" ? [{ name, state, conclusion, created_at }] : [],
    );
  }
  // A person who cannot read the whole pull request gets the same answer as an unknown one, so a
  // request never reveals that some affected path is hidden from them.
  async function readingReviewer(p: Pull, identity: string) {
    const person = await reviewer?.(identity);
    const item = comparison(p);
    const [snap] = person && item ? await batch(person.compare, [item]) : [null];
    if (!person || !snap?.evidence) throw new PullError(400, "reviewer_unavailable");
    if (person.sub === p.opener) return invalid();
    return person.sub;
  }
  // Best effort, after a confirmed merge only: no failure here may look like a failed merge.
  async function deleteSource(p: Pull, tip: string | null) {
    if (!branches || !tip) return false;
    try {
      // Losing the branch would hide another open pull request that still needs it.
      const used = (await store.candidates({ states: ACTIVE_STATES })).some(
        (o) => o.number !== p.number && (o.source === p.source || o.target === p.source),
      );
      return !used && (await branches.remove(p.source, tip));
    } catch {
      return false;
    }
  }
  return async (number: number | undefined, input: unknown) => {
    const parsed = pullCommands.safeParse(input);
    if (!parsed.success) return invalid();
    const cmd = parsed.data;
    if (cmd.action === "create") {
      const target = cmd.target ?? defaultBranch;
      if (number !== undefined || target === cmd.source) return invalid();
      const [snap] = await batch(compare, [{ source: cmd.source, target }]);
      if (!snap?.evidence || !snap.patch.length) return missing();
      const created = await store.create(actor, { ...cmd, target }, snap);
      if (dispatchCi && created && typeof created === "object" && "number" in created) await dispatchCi({ prNumber: Number(created.number), headSha: snap.evidence.head, triggerIdentity: actor.sub, explicitApproval: false, changedPaths: snap.patch.map((file) => file.path), sourceBranch: cmd.source, unmergedCommits: Array.isArray(snap.commits) ? snap.commits : [], unmergedCommitsTruncated: Boolean(snap.commits_truncated) });
      return created;
    }
    if (cmd.action === "list") {
      if (number !== undefined) return invalid();
      const self = (value?: string) => (value === "@me" ? actor.sub : value);
      return list({ ...cmd, author: self(cmd.author), reviewer: self(cmd.reviewer) });
    }
    const { p, writable } = (number && (await find(number))) || missing();
    if (isPullWrite(cmd.action) && p.state !== "open") stale();
    if ("revision" in cmd && cmd.revision && p.revision !== cmd.revision) stale();
    const requireOwner = () => {
      if (!writable && (actor.sub !== p.opener || actor.iss !== p.issuer)) throw new PullError(403, "forbidden");
    };
    switch (cmd.action) {
      case "view":
        return { ...(await store.detail(p)), writable, checks: await checks(p) };
      case "comments":
      case "reviews":
        return (await store.detail(p)).feedback.filter((f) => Boolean(f.opinion) === (cmd.action === "reviews"));
      case "checks":
        return checks(p);
      case "diff":
        return { revision: p.revision, files: await store.patch(p) };
      case "comment":
        if (
          [cmd.line, cmd.side, cmd.path].some((v) => v !== undefined) &&
          (!cmd.line || !cmd.side || !cmd.path || !anchor(await store.patch(p), cmd.path, cmd.side, cmd.line))
        )
          return invalid();
        // A reply belongs to its thread's line, it cannot name another one.
        if (cmd.parent_comment_id && cmd.path) return invalid();
        return store.feedback(p, actor.sub, cmd);
      case "resolve":
      case "unresolve":
        requireOwner();
        return store.resolve(p, cmd.comment_id, actor.sub, cmd.action === "resolve");
      case "ready":
      case "convert_to_draft":
        requireOwner();
        return store.setDraft(p, cmd.action === "convert_to_draft");
      case "edit":
        requireOwner();
        if (cmd.title === undefined && cmd.description === undefined) return invalid();
        return store.edit(p, cmd);
      case "request_reviewer":
        requireOwner();
        return store.requestReviewer(p, await readingReviewer(p, cmd.reviewer), actor.sub);
      case "remove_reviewer":
        // An ID is taken as is: the person may have left the workspace since the request.
        requireOwner();
        return store.removeReviewer(
          p,
          (cmd.reviewer.includes("@") && (await reviewer?.(cmd.reviewer))?.sub) || cmd.reviewer,
        );
      case "review":
        {
          const feedback = await store.feedback(p, actor.sub, { ...cmd, body: cmd.body ?? "" });
          if (dispatchCi && cmd.opinion === "approve") await dispatchCi({ prNumber: p.number, headSha: p.evidence.head, triggerIdentity: actor.sub, explicitApproval: true, changedPaths: (await store.patch(p)).map((file) => file.path), sourceBranch: p.source, unmergedCommits: [] });
          return feedback;
        }
      case "close":
        requireOwner();
        return store.close(p);
      case "merge": {
        if (!writable) throw new PullError(403, "forbidden");
        if (p.draft) throw new PullError(409, "draft_pr");
        await enforceMergeProtection(store, p, mergeProtection);
        const base = comparison(p);
        if (!base) return missing();
        const plan = { ...base, strategy: cmd.strategy };
        // Read before publication, which refuses a source that moved since the reviewed revision:
        // after a merge this tip is exactly what was merged, and later commits keep the branch.
        const removable = cmd.delete_source_branch && p.source !== defaultBranch;
        const sourceTip = removable ? await (branches?.tip(p.source).catch(() => null) ?? null) : null;
        const [prepared] = await batch(compare, [plan]);
        if (prepared === null) return missing();
        if (!prepared?.intended) throw new PullError(409, "merge_refused");
        const tip = prepared.intended;
        await store.claim(p, actor.sub, cmd.operation, cmd.strategy, tip);
        try {
          const [result] = await batch(compare, [{ ...plan, publish: tip }]);
          if (result === null) {
            // A signed negative authorization response precedes any write.
            await store.finish(p, tip, "refused");
            return missing();
          }
          if (result?.outcome === "merged" || result?.outcome === "refused") {
            await store.finish(p, tip, result.outcome);
            if (result.outcome === "refused") throw new PullError(409, "merge_refused");
            if (!(await find(p.number))) return missing();
            return {
              state: "merged",
              ...(cmd.delete_source_branch ? { source_branch_deleted: await deleteSource(p, sourceTip) } : {}),
            };
          }
        } catch (error) {
          if (error instanceof PullError) throw error;
        }
        throw new PullError(503, "merge_outcome_unknown");
      }
    }
  };
}

export const MAX_CHECK_FRONTIERS = 128;
export const MAX_CHECK_PATHS_PER_FRONTIER = 512;
export const MAX_CHECK_TOTAL_PATHS = 4096;
export const MAX_CHECK_MANIFEST_BYTES = 256 * 1024;

const oid = z.string().regex(/^[0-9a-f]{40}$/);
const checkSchema = z.strictObject({
  revision,
  key: text.pipe(z.string().max(256)),
  name: text.pipe(z.string().max(256)),
  state: z.enum(["queued", "running", "completed"]),
  conclusion: z.enum(["success", "failure", "cancelled", "skipped"]).optional(),
  inputs: z.strictObject({
    base: oid,
    head: oid,
    target: oid,
    images: z.record(
      oid,
      z
        .array(
          z
            .string()
            .min(1)
            .max(4096)
            .refine((p) => !p.includes("\0")),
        )
        .min(1)
        .max(MAX_CHECK_PATHS_PER_FRONTIER),
    ),
  }),
});

export const checkEvidenceSchema = checkSchema.shape.inputs.refine((inputs) => {
  const frontiers = Object.values(inputs.images);
  return frontiers.length > 0 && frontiers.length <= MAX_CHECK_FRONTIERS &&
    frontiers.reduce((sum, paths) => sum + paths.length, 0) <= MAX_CHECK_TOTAL_PATHS &&
    Buffer.byteLength(JSON.stringify(inputs)) <= MAX_CHECK_MANIFEST_BYTES;
});

// The producer attests to the entire checkout, including inputs beyond the PR.
// It cannot supply an actor. Dispatch always resolves the stored opener anew.
export async function recordCheck(
  store: Store,
  number: number,
  producer: string,
  input: unknown,
  asOpener: (p: Pull) => Promise<Compare>,
) {
  const parsed = checkSchema.safeParse(input);
  if (!parsed.success) return invalid();
  const run = parsed.data;
  if ((run.state === "completed") !== Boolean(run.conclusion) || !checkEvidenceSchema.safeParse(run.inputs).success)
    return invalid();
  const p = (await store.candidates({ number })).find((row) => row.number === number) ?? missing();
  const compare = await asOpener(p);
  const completed = run.state === "completed";
  const parsedEvidence = storedEvidenceSchema.safeParse(await store.evidence(p, run.revision));
  const evidence =
    parsedEvidence.success && Object.keys(parsedEvidence.data.images).length ? parsedEvidence.data : undefined;
  if (
    !evidence ||
    evidence.head !== run.inputs.head ||
    evidence.target !== run.inputs.target ||
    evidence.base !== run.inputs.base ||
    (!completed && (p.state !== "open" || run.revision !== p.revision))
  )
    stale();
  for (const [at, paths] of Object.entries(evidence.images)) {
    const inputs = new Set(run.inputs.images[at]);
    if (!paths.every((path) => inputs.has(path))) return invalid();
  }
  const base = comparison(p, run.inputs);
  if (!base) return missing();
  const [proof] = await batch(compare, [{ ...base, frozen: completed }]);
  if (!proof || (completed ? typeof proof.merged !== "boolean" : !proof.evidence || proof.patch.length))
    return missing();
  await store.record({ ...p, revision: run.revision }, { ...run, producer });
  return { state: run.state };
}
