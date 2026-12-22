// Lean merge protection cases, replayed on the production merge service. Production enforces the
// v1 policy, so `expected_v1` is compared. The two generalized fields exist in the model only.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { saveableMergeProtectionPolicySchema } from "./pull-protection-settings.ts";
import type { pullStore } from "./pull-store.ts";
import { matchesProtectedPath, mergeProtectionPolicySchema, pullService } from "./pulls.ts";

type Verdict = "allowed" | "invalid_policy" | "approval_required" | "ci_required" | "threads_unresolved";
interface Evidence {
  base: string;
  head: string;
  target: string;
  images: Record<string, string[]>;
}
interface FileEdit {
  old: string | null;
  new: string | null;
}
interface Merge {
  id: string;
  policy: {
    enabled: boolean;
    protected_paths: string[];
    require_third_party_approval: boolean;
    require_green_ci: boolean;
    required_approvals: number;
    require_resolved_threads: boolean;
  };
  opener: string;
  revision: string;
  evidence: Evidence;
  diff: FileEdit[];
  history: FileEdit[][];
  reviews: { author: string; revision: string; opinion: string }[];
  checks: { conclusion: string | null; inputs: Evidence }[];
  expected: Verdict;
  expected_v1: Verdict;
}
interface PathCheck {
  pattern: string;
  path: string;
  expected: boolean;
}

const vectors: { schema_version: number; merges: Merge[]; path_checks: PathCheck[] } = JSON.parse(
  readFileSync(new URL("../../formal/vectors/merge_protection.json", import.meta.url), "utf8"),
);
assert.equal(vectors.schema_version, 1, "unsupported merge protection vector schema");
assert.deepEqual([vectors.merges.length, vectors.path_checks.length], [45, 24]);

const REFUSALS: Partial<Record<Verdict, { status: number; message: string }>> = {
  invalid_policy: { status: 500, message: "merge_protection_invalid" },
  approval_required: { status: 409, message: "protected_path_approval_required" },
  ci_required: { status: 409, message: "protected_path_ci_required" },
};

for (const c of vectors.merges) {
  test(`Lean merge protection parity: ${c.id}`, async () => {
    const policy = {
      enabled: c.policy.enabled,
      protectedPaths: c.policy.protected_paths,
      requireThirdPartyApproval: c.policy.require_third_party_approval,
      requireGreenCi: c.policy.require_green_ci,
    };
    assert.equal(saveableMergeProtectionPolicySchema.safeParse(policy).success, c.expected_v1 !== "invalid_policy");

    const { evidence, revision } = c;
    const pull = { number: 1, source: "topic", target: "main", opener: c.opener, issuer: "i", state: "open", revision, evidence, history: [evidence] };
    let claimed = 0;
    const store = {
      candidates: async () => [pull],
      detail: async () => ({ number: 1, feedback: c.reviews }),
      // The gateway diffs without rename detection: a rename is a deletion and a creation.
      patch: async () =>
        c.diff.flatMap((edit) => [...new Set([edit.old, edit.new])].flatMap((path) => (path === null ? [] : [{ path, diff: "" }]))),
      runs: async () =>
        c.checks.map(({ conclusion, inputs }) => ({ state: conclusion === null ? "running" : "completed", conclusion, inputs })),
      claim: async () => void claimed++,
      finish: async () => {},
    } as unknown as ReturnType<typeof pullStore>;
    const service = pullService(
      store,
      { iss: "i", sub: c.opener, emails: [] },
      "main",
      async (items) =>
        items.map((item) => {
          const { publish, strategy } = item as { publish?: string; strategy?: string };
          if (publish) return { outcome: "merged" };
          return strategy ? { intended: "tip" } : { evidence, patch: [], writable: true };
        }),
      undefined,
      policy,
    );
    const merge = service(1, { action: "merge", revision, strategy: "merge", operation: randomUUID() });
    // A request without evidence is already hidden before the policy is consulted.
    const hidden = Object.keys(evidence.images).length === 0;
    const refusal = hidden ? { status: 404, message: "not_found" } : REFUSALS[c.expected_v1];
    if (hidden) assert.notEqual(c.expected_v1, "allowed");
    if (refusal) await assert.rejects(merge, refusal);
    else assert.deepEqual(await merge, { state: "merged" });
    assert.equal(claimed, refusal ? 0 : 1);
  });
}

test("the generalized fields are not accepted by production yet", () => {
  const v1 = { enabled: true, protectedPaths: ["**"], requireThirdPartyApproval: true, requireGreenCi: true };
  assert.ok(mergeProtectionPolicySchema.safeParse(v1).success);
  for (const field of [{ requiredApprovals: 2 }, { requireResolvedThreads: true }]) {
    assert.ok(!mergeProtectionPolicySchema.safeParse({ ...v1, ...field }).success);
  }
});

// A file name that itself starts with "*" consumes the pattern's star as a literal and escapes
// the pattern. Remove these entries once the production matcher tries the wildcard first.
const KNOWN_DIVERGENCES = new Set(["docs/*x.md", "docs/**.md"]);

test("Lean merge protection parity: protected path patterns", () => {
  for (const { pattern, path, expected } of vectors.path_checks) {
    assert.equal(matchesProtectedPath(path, [pattern]), KNOWN_DIVERGENCES.has(path) ? !expected : expected, `${pattern} ${path}`);
  }
});
