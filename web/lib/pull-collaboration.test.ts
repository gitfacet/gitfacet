import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import test, { after } from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { MAX_PULL_REVIEWERS, MAX_REPO_PULLS, pullStore, type Evidence, type PullDb } from "./pull-store.ts";
import { MAX_LIST_TOTAL, pullService, type MergeProtectionInput, type PullCollaboration } from "./pulls.ts";

const workspaceId = "00000000-0000-4000-8000-000000000001";
const issuer = "https://issuer.test";
const oid = (n: number) => n.toString(16).padStart(40, "0");
const migration = (name: string) => readFileSync(new URL(`../db/migrations/${name}.sql`, import.meta.url), "utf8");
const conflict = (message: string) => ({ status: 409, message });
const notFound = { status: 404, message: "not_found" };
const forbidden = { status: 403, message: "forbidden" };
const badRequest = { status: 400, message: "invalid_request" };

const databases: PGlite[] = [];
after(() => Promise.all(databases.map((pg) => pg.close())));
async function database() {
  const pg = new PGlite();
  databases.push(pg);
  await pg.exec("CREATE TABLE workspace_repos (id uuid, workspace_id uuid, PRIMARY KEY(id,workspace_id))");
  await pg.exec(migration("0011_pull_requests"));
  await pg.exec(migration("0016_pull_merge_protections"));
  return pg;
}

let migrated: Promise<PGlite> | undefined;
const shared = () =>
  (migrated ??= database().then(async (pg) => {
    await pg.exec(migration("0019_pr_parity_and_rulesets"));
    return pg;
  }));

/** A new repository where alice opens, wendy writes, bob and rita read, and mallory cannot read the change. */
async function world() {
  const pg = await shared();
  const repoId = randomUUID();
  await pg.query("INSERT INTO workspace_repos VALUES ($1,$2)", [repoId, workspaceId]);
  const db = {
    async query(sql: string, values: unknown[] = []) {
      const result = await pg.query(sql, values);
      return { rows: result.rows, rowCount: result.rows.length || result.affectedRows };
    },
    async withTransaction<T>(fn: (tx: PullDb) => Promise<T>) {
      await pg.exec("BEGIN");
      try {
        const out = await fn(db as unknown as PullDb);
        await pg.exec("COMMIT");
        return out;
      } catch (error) {
        await pg.exec("ROLLBACK");
        throw error;
      }
    },
  } as unknown as PullDb;
  const store = pullStore(db, workspaceId, repoId);
  const readers = new Set(["alice", "wendy", "bob", "rita"]);
  const writers = new Set(["wendy"]);
  const emails: Record<string, string> = { "rita@example.test": "rita", "mallory@example.test": "mallory", "alice@example.test": "alice" };
  const evidence = (head: number): Evidence => ({
    base: oid(1),
    head: oid(head),
    target: oid(1),
    images: { [oid(1)]: ["docs/guide.md"] },
  });
  const git = { evidence: evidence(2), outcome: "merged", merged: false, publications: 0 };
  const compareAs = (sub: string) => async (items: unknown[]) =>
    items.map((value) => {
      const item = value as { strategy?: string; publish?: string; frozen?: boolean; expected?: Evidence };
      if (!readers.has(sub)) return null;
      if (item.publish) {
        git.publications++;
        git.merged = git.outcome === "merged";
        return { outcome: git.outcome };
      }
      if (item.strategy) return { intended: oid(9) };
      if (item.frozen) return { merged: git.merged };
      const patch =
        item.expected?.head === git.evidence.head
          ? []
          : [{ path: "docs/guide.md", diff: "@@ -1 +1 @@\n-before\n+after\n" }];
      return { evidence: git.evidence, patch, writable: writers.has(sub) };
    });
  const reviewer: PullCollaboration["reviewer"] = async (identity) => {
    const sub = emails[identity] ?? identity;
    return ["alice", "wendy", "bob", "rita", "mallory"].includes(sub) || sub.startsWith("reader-")
      ? { sub, compare: compareAs(sub.startsWith("reader-") ? "rita" : sub) }
      : null;
  };
  const as = (sub: string, policy?: MergeProtectionInput, branches?: PullCollaboration["branches"]) =>
    pullService(store, { iss: issuer, sub, emails: [] }, "main", compareAs(sub), undefined, policy, { reviewer, branches });
  const open = async (fields: Record<string, unknown> = {}) =>
    (await as("alice")(undefined, { action: "create", source: "topic", title: "Guide", ...fields })) as { number: number; revision: string };
  const view = async (number = 1, sub = "alice") =>
    (await as(sub)(number, { action: "view" })) as Awaited<ReturnType<typeof store.detail>> & { revision: string };
  const merge = async (
    { policy, branches, sub = "wendy", number = 1, ...fields }: { policy?: MergeProtectionInput; branches?: PullCollaboration["branches"]; sub?: string; number?: number; delete_source_branch?: boolean } = {},
  ) => {
    const { revision } = await view(number, sub);
    return as(sub, policy, branches)(number, { action: "merge", revision, strategy: "squash", operation: randomUUID(), ...fields });
  };
  const push = (head: number) => void (git.evidence = evidence(head));
  return { store, repoId, git, as, open, view, merge, push, readers };
}

test("migration 0019 keeps existing pull requests, feedback and merge protections unchanged", async () => {
  const pg = await database();
  const repoId = randomUUID();
  await pg.query("INSERT INTO workspace_repos VALUES ($1,$2)", [repoId, workspaceId]);
  const revision = randomUUID();
  await pg.exec("BEGIN");
  await pg.query(
    `INSERT INTO pull_requests(workspace_id,repo_id,number,opener,issuer,source,target,title,description,revision,created_at)
     VALUES ($1,$2,7,'alice','iss','topic','main','Old','',$3,'2026-01-02T03:04:05Z')`,
    [workspaceId, repoId, revision],
  );
  await pg.query("INSERT INTO pull_revisions(workspace_id,repo_id,number,revision,evidence,patch) VALUES ($1,$2,7,$3,'{}','[]')", [workspaceId, repoId, revision]);
  await pg.query("INSERT INTO pull_feedback(workspace_id,repo_id,number,revision,author,body) VALUES ($1,$2,7,$3,'bob','Old comment')", [workspaceId, repoId, revision]);
  await pg.query("INSERT INTO pull_merge_protections(workspace_id,repo_id,enabled,protected_paths,require_third_party_approval,require_green_ci,updated_by) VALUES ($1,$2,true,'[\"docs/**\"]',true,false,'alice')", [workspaceId, repoId]);
  await pg.exec("COMMIT");
  // A second run must be harmless.
  for (let i = 0; i < 2; i++) await pg.exec(migration("0019_pr_parity_and_rulesets"));

  const row = async (sql: string) => (await pg.query(sql)).rows[0];
  assert.deepEqual(await row("SELECT draft, updated_at=created_at AS same FROM pull_requests"), { draft: false, same: true });
  assert.deepEqual(await row("SELECT body,parent_comment_id,resolved_at,resolved_by FROM pull_feedback"), {
    body: "Old comment",
    parent_comment_id: null,
    resolved_at: null,
    resolved_by: null,
  });
  assert.deepEqual(
    await row("SELECT enabled,require_green_ci,required_approvals,require_resolved_threads,required_checks,require_pull_request_on_default_branch FROM pull_merge_protections"),
    {
      enabled: true,
      require_green_ci: false,
      required_approvals: 0,
      require_resolved_threads: false,
      required_checks: [],
      require_pull_request_on_default_branch: false,
    },
  );
  await assert.rejects(pg.query("UPDATE pull_merge_protections SET required_approvals=6"));
  await assert.rejects(pg.query("UPDATE pull_merge_protections SET required_checks='{}'"));
});

test("a draft cannot merge until its opener or a writer marks it as ready", async () => {
  const w = await world();
  await w.open({ draft: true });
  assert.equal((await w.view()).draft, true);
  await assert.rejects(w.merge(), conflict("draft_pr"));
  assert.equal(w.git.publications, 0);

  await assert.rejects(w.as("bob")(1, { action: "ready" }), forbidden);
  assert.deepEqual(await w.as("alice")(1, { action: "ready" }), { number: 1, draft: false });
  assert.deepEqual(await w.as("wendy")(1, { action: "convert_to_draft" }), { number: 1, draft: true });
  await assert.rejects(w.merge(), conflict("draft_pr"));

  // A conversion that lands between authorization and publication still stops the merge.
  const [pull] = await w.store.candidates();
  await assert.rejects(w.store.claim(pull, "wendy", randomUUID(), "squash", oid(9)), conflict("draft_pr"));
  assert.equal((await w.view()).state, "open");

  await w.as("alice")(1, { action: "ready" });
  assert.deepEqual(await w.merge(), { state: "merged" });
  await assert.rejects(w.as("alice")(1, { action: "convert_to_draft" }), conflict("revision_conflict"));
});

test("reviewers must be able to read the whole pull request, and the refusal reveals nothing", async () => {
  const w = await world();
  await w.open();
  const request = (reviewer: string, sub = "alice") => w.as(sub)(1, { action: "request_reviewer", reviewer });
  assert.deepEqual(await request("rita@example.test"), { reviewer: "rita", requested: true });
  // Asking twice keeps one request.
  assert.deepEqual(await request("rita", "wendy"), { reviewer: "rita", requested: true });
  const { reviewers } = await w.view();
  assert.deepEqual(reviewers.map(({ reviewer, requested_by }) => ({ reviewer, requested_by })), [{ reviewer: "rita", requested_by: "alice" }]);

  const refusals = [];
  for (const reviewer of ["mallory", "mallory@example.test", "nobody", "nobody@example.test"])
    refusals.push(await request(reviewer).then(() => assert.fail(), ({ status, message }) => ({ status, message })));
  for (const refusal of refusals) assert.deepEqual(refusal, { status: 400, message: "reviewer_unavailable" });
  await assert.rejects(request("alice@example.test"), badRequest);
  await assert.rejects(request("wendy", "bob"), forbidden);
  assert.equal((await w.view()).reviewers.length, 1);

  await assert.rejects(w.as("bob")(1, { action: "remove_reviewer", reviewer: "rita" }), forbidden);
  assert.deepEqual(await w.as("alice")(1, { action: "remove_reviewer", reviewer: "rita@example.test" }), { reviewer: "rita", requested: false });
  await assert.rejects(w.as("alice")(1, { action: "remove_reviewer", reviewer: "rita" }), notFound);

  for (let i = 0; i < MAX_PULL_REVIEWERS; i++) await request("reader-" + i);
  await assert.rejects(request("rita"), conflict("limit_exceeded"));
});

test("list filters combine opener, reviewer and draft state", async () => {
  const w = await world();
  await w.open({ source: "one", draft: true });
  await w.open({ source: "two" });
  await w.as("wendy")(undefined, { action: "create", source: "three", title: "Other" });
  await w.as("alice")(2, { action: "request_reviewer", reviewer: "rita" });
  await w.as("wendy")(3, { action: "request_reviewer", reviewer: "rita" });
  const list = async (filter: Record<string, unknown>, sub = "rita") => {
    const page = (await w.as(sub)(undefined, { action: "list", ...filter })) as { items: { number: number }[]; total: number };
    assert.equal(page.total, page.items.length);
    return page.items.map((item) => item.number);
  };
  assert.deepEqual(await list({}), [3, 2, 1]);
  assert.deepEqual(await list({ draft: "true" }), [1]);
  assert.deepEqual(await list({ draft: false }), [3, 2]);
  assert.deepEqual(await list({ author: "alice" }), [2, 1]);
  assert.deepEqual(await list({ author: "@me" }, "wendy"), [3]);
  assert.deepEqual(await list({ reviewer: "@me" }), [3, 2]);
  assert.deepEqual(await list({ reviewer: "@me", author: "alice" }), [2]);
  assert.deepEqual(await list({ reviewer: "bob" }), []);
  assert.deepEqual(await list({}, "mallory"), []);
  await assert.rejects(list({ draft: "maybe" }), badRequest);
});

test("replies stay in one thread, and only a thread root can be resolved", async () => {
  const w = await world();
  const { revision } = await w.open();
  await w.open({ source: "other" });
  const comment = async (fields: Record<string, unknown>, sub = "bob", number = 1) =>
    ((await w.as(sub)(number, { action: "comment", revision, body: "Text", ...fields })) as { id: string }).id;
  const root = await comment({ path: "docs/guide.md", side: "new", line: 1 });
  const reply = await comment({ parent_comment_id: root }, "alice");
  const nested = await comment({ parent_comment_id: reply });
  const general = await comment({});
  const { id: review } = (await w.as("bob")(1, { action: "review", revision, opinion: "comment", body: "Review" })) as { id: string };

  const thread = (await w.view()).feedback;
  assert.equal(thread.find((f) => f.id === reply)?.parent_comment_id, root);
  assert.equal(thread.find((f) => f.id === nested)?.parent_comment_id, root);
  assert.equal(thread.find((f) => f.id === root)?.parent_comment_id, null);

  await assert.rejects(comment({ parent_comment_id: randomUUID() }), notFound);
  await assert.rejects(comment({ parent_comment_id: review }), notFound);
  await assert.rejects(comment({ parent_comment_id: root, path: "docs/guide.md", side: "new", line: 1 }), badRequest);
  // A comment of another pull request is never a parent.
  const other = (await w.view(2)).revision;
  await assert.rejects(comment({ parent_comment_id: root, revision: other }, "bob", 2), notFound);

  const resolve = (comment_id: string, sub = "alice", action = "resolve", number = 1) => w.as(sub)(number, { action, comment_id });
  await assert.rejects(resolve(root, "bob"), forbidden);
  for (const id of [reply, general, review, randomUUID()]) await assert.rejects(resolve(id), notFound);
  await assert.rejects(resolve(root, "alice", "resolve", 2), notFound);
  await resolve(root);
  // Resolving again keeps the first resolution.
  await resolve(root, "wendy");
  const resolved = (await w.view()).feedback.find((f) => f.id === root)!;
  assert.equal(resolved.resolved_by, "alice");
  assert.ok(resolved.resolved_at);
  await resolve(root, "wendy", "unresolve");
  const reopened = (await w.view()).feedback.find((f) => f.id === root)!;
  assert.deepEqual([reopened.resolved_at, reopened.resolved_by], [null, null]);
});

test("the opener or a writer edits the title and description of an open pull request", async () => {
  const w = await world();
  const { revision } = await w.open({ description: "First" });
  const edit = (fields: Record<string, unknown>, sub = "alice") => w.as(sub)(1, { action: "edit", ...fields });
  await edit({ title: "  New title  " });
  assert.deepEqual([(await w.view()).title, (await w.view()).description], ["New title", "First"]);
  await edit({ description: "" }, "wendy");
  assert.deepEqual([(await w.view()).title, (await w.view()).description], ["New title", ""]);
  // An edit does not create a revision, so existing reviews stay current.
  assert.equal((await w.view()).revision, revision);

  await assert.rejects(edit({ title: "Mine" }, "bob"), forbidden);
  for (const fields of [{}, { title: " " }, { title: "x".repeat(257) }, { title: "a\0" }, { title: "ok", state: "merged" }, { description: "x".repeat(32769) }])
    await assert.rejects(edit(fields), badRequest);
  await assert.rejects(edit({ title: "Late", revision: randomUUID() }), conflict("revision_conflict"));
  await w.as("alice")(1, { action: "close", revision });
  await assert.rejects(edit({ title: "Closed" }), conflict("revision_conflict"));
});

test("a member without rights gets the same 404 as for a missing pull request, and changes nothing", async () => {
  const w = await world();
  const { revision } = await w.open();
  const { id: comment_id } = (await w.as("bob")(1, { action: "comment", revision, body: "Secret plan", path: "docs/guide.md", side: "new", line: 1 })) as { id: string };
  const before = JSON.stringify(await w.view());
  for (const command of [
    { action: "view" },
    { action: "diff" },
    { action: "comments" },
    { action: "ready" },
    { action: "convert_to_draft" },
    { action: "edit", title: "Stolen" },
    { action: "request_reviewer", reviewer: "rita" },
    { action: "remove_reviewer", reviewer: "rita" },
    { action: "resolve", comment_id },
    { action: "unresolve", comment_id },
    { action: "comment", revision, body: "Hi", parent_comment_id: comment_id },
    { action: "merge", revision, strategy: "squash", operation: randomUUID(), delete_source_branch: true },
  ])
    for (const number of [1, 999]) await assert.rejects(w.as("mallory")(number, command), notFound, command.action);
  assert.equal(JSON.stringify(await w.view()), before);

  // Losing access also removes a person who was already asked to review.
  await w.as("alice")(1, { action: "request_reviewer", reviewer: "rita" });
  w.readers.delete("rita");
  await assert.rejects(w.as("rita")(1, { action: "view" }), notFound);
  assert.equal(((await w.as("rita")(undefined, { action: "list", reviewer: "@me" })) as { total: number }).total, 0);
});

test("the source branch is deleted only after a confirmed merge, and a failure never fails the merge", async (t) => {
  const tip = async () => oid(2);
  const run = async (
    { source = "topic", outcome = "merged", ...branches }: Partial<NonNullable<PullCollaboration["branches"]>> & { source?: string; outcome?: string },
    prepare?: (w: Awaited<ReturnType<typeof world>>) => Promise<unknown>,
    request = true,
  ) => {
    const w = await world();
    await w.open({ source, ...(source === "main" ? { target: "release" } : {}) });
    await prepare?.(w);
    w.git.outcome = outcome;
    const removed: [string, string, string][] = [];
    const remove = async (branch: string, at: string) => {
      removed.push([branch, at, (await w.store.candidates()).find((p) => p.number === 1)!.state]);
      return branches.remove ? branches.remove(branch, at) : true;
    };
    const result = await w
      .merge({ branches: { tip: branches.tip ?? tip, remove }, ...(request ? { delete_source_branch: true } : {}) })
      .catch((error) => ({ status: error.status, message: error.message }));
    return { result, removed };
  };
  const kept = { state: "merged", source_branch_deleted: false };

  await t.test("deletes at the reviewed tip, once merged", async () => {
    assert.deepEqual(await run({}), {
      result: { state: "merged", source_branch_deleted: true },
      removed: [["topic", oid(2), "merged"]],
    });
  });
  await t.test("does nothing unless asked", async () => {
    assert.deepEqual(await run({}, undefined, false), { result: { state: "merged" }, removed: [] });
  });
  await t.test("a refused merge keeps the branch", async () => {
    assert.deepEqual(await run({ outcome: "refused" }), { result: conflict("merge_refused"), removed: [] });
  });
  await t.test("an unknown outcome keeps the branch", async () => {
    assert.deepEqual(await run({ outcome: "pending" }), { result: { status: 503, message: "merge_outcome_unknown" }, removed: [] });
  });
  await t.test("a refused or failing deletion still reports the merge", async () => {
    assert.deepEqual((await run({ remove: async () => false })).result, kept);
    assert.deepEqual((await run({ remove: async () => { throw new Error("offline"); } })).result, kept);
  });
  await t.test("an unreadable tip still merges", async () => {
    assert.deepEqual(await run({ tip: async () => null }), { result: kept, removed: [] });
    assert.deepEqual(await run({ tip: async () => { throw new Error("offline"); } }), { result: kept, removed: [] });
  });
  await t.test("the default branch is never deleted", async () => {
    assert.deepEqual(await run({ source: "main" }), { result: kept, removed: [] });
  });
  await t.test("a branch another open pull request needs is kept", async () => {
    const asSource = await run({}, (w) => w.open({ target: "release" }));
    assert.deepEqual(asSource, { result: kept, removed: [] });
    const asTarget = await run({}, (w) => w.open({ source: "stacked", target: "topic" }));
    assert.deepEqual(asTarget, { result: kept, removed: [] });
  });
});

test("repository rules cover every pull request, whatever paths it changes", async (t) => {
  const rules = (fields: Partial<MergeProtectionInput>): MergeProtectionInput => ({
    enabled: true,
    protectedPaths: [],
    requireThirdPartyApproval: true,
    requireGreenCi: true,
    ...fields,
  });
  const review = async (w: Awaited<ReturnType<typeof world>>, sub: string, opinion: string) =>
    w.as(sub)(1, { action: "review", opinion, revision: (await w.view()).revision });

  await t.test("requiredApprovals counts distinct current approvals from other people", async () => {
    const w = await world();
    await w.open();
    const policy = rules({ requiredApprovals: 2 });
    const missing = conflict("required_approvals_missing");
    await assert.rejects(w.merge({ policy }), missing);
    await review(w, "alice", "approve");
    await review(w, "bob", "approve");
    await review(w, "bob", "approve");
    await assert.rejects(w.merge({ policy }), missing);
    await review(w, "rita", "request_changes");
    await assert.rejects(w.merge({ policy }), conflict("changes_requested"));
    await review(w, "rita", "approve");
    // A push makes every approval outdated.
    w.push(3);
    await assert.rejects(w.merge({ policy }), missing);
    await review(w, "bob", "approve");
    await review(w, "rita", "approve");
    assert.deepEqual(await w.merge({ policy }), { state: "merged" });
  });

  await t.test("requireResolvedThreads covers inline threads, including outdated ones", async () => {
    const w = await world();
    const { revision } = await w.open();
    const policy = rules({ requireResolvedThreads: true });
    const { id } = (await w.as("bob")(1, { action: "comment", revision, body: "Why?", path: "docs/guide.md", side: "new", line: 1 })) as { id: string };
    await w.as("alice")(1, { action: "comment", revision, body: "Because", parent_comment_id: id });
    await w.as("bob")(1, { action: "comment", revision, body: "General remark" });
    await assert.rejects(w.merge({ policy }), conflict("unresolved_threads"));
    w.push(3);
    await assert.rejects(w.merge({ policy }), conflict("unresolved_threads"));
    await w.as("alice")(1, { action: "resolve", comment_id: id });
    assert.deepEqual(await w.merge({ policy }), { state: "merged" });
  });

  await t.test("requiredChecks needs the latest run of each name to pass on this revision", async () => {
    const w = await world();
    await w.open();
    const policy = rules({ requiredChecks: ["build", "lint/web"] });
    const missing = conflict("required_checks_missing");
    let key = 0;
    const record = async (name: string, conclusion: string, inputs = w.git.evidence) => {
      const [pull] = await w.store.candidates();
      await w.store.record(pull, { producer: "ci", key: `run-${key++}`, name, inputs, state: "completed", conclusion });
    };
    await assert.rejects(w.merge({ policy }), missing);
    await record("build", "success");
    await assert.rejects(w.merge({ policy }), missing);
    await record("lint/web", "skipped");
    await assert.rejects(w.merge({ policy }), missing);
    await record("lint/web", "success", { ...w.git.evidence, head: oid(8) });
    await assert.rejects(w.merge({ policy }), missing);
    await record("lint/web", "success");
    await record("build", "failure");
    await assert.rejects(w.merge({ policy }), missing);
    await record("build", "success");
    // A failing check nobody requires does not block.
    await record("optional", "failure");
    assert.deepEqual(await w.merge({ policy }), { state: "merged" });
  });

  await t.test("a disabled policy and a direct-push rule alone block no merge", async () => {
    for (const policy of [
      rules({ enabled: false, requiredApprovals: 5, requireResolvedThreads: true, requiredChecks: ["build"] }),
      rules({ requirePullRequestOnDefaultBranch: true }),
    ]) {
      const w = await world();
      await w.open();
      assert.deepEqual(await w.merge({ policy }), { state: "merged" });
    }
  });

  await t.test("an invalid policy fails closed", async () => {
    const w = await world();
    await w.open();
    for (const fields of [{ requiredApprovals: 6 }, { requiredApprovals: -1 }, { requiredChecks: ["bad name"] }, { requiredChecks: ["a", "a"] }, { requiredChecks: Array.from({ length: 21 }, (_, i) => "c" + i) }, {}])
      await assert.rejects(w.merge({ policy: rules(fields) }), { status: 500, message: "merge_protection_invalid" });
    assert.equal(w.git.publications, 0);
  });
});

type Page = { items: { number: number; state: string }[]; total: number; before: number | null };
/** Fills a repository with `count` closed or merged requests. Those `hidden` accepts touch a secret path. */
async function history(count: number, hidden: (n: number) => boolean = () => false) {
  const w = await world();
  const pg = await shared();
  const secret = Array.from({ length: count }, (_, i) => i + 1).filter(hidden);
  await pg.query(
    `WITH n AS (SELECT n, gen_random_uuid() AS revision FROM generate_series(1,$3::int) n),
     p AS (INSERT INTO pull_requests(workspace_id,repo_id,number,opener,issuer,source,target,title,description,state,revision)
       SELECT $1,$2,n,'alice',$4,'topic','main','Old '||n,'',CASE WHEN n%10=0 THEN 'closed' ELSE 'merged' END,revision FROM n),
     r AS (INSERT INTO pull_revisions(workspace_id,repo_id,number,revision,evidence,patch)
       SELECT $1,$2,n,revision,CASE WHEN n=ANY($5::int[]) THEN $6::jsonb ELSE $7::jsonb END,'[{"path":"docs/guide.md","diff":"+old"}]' FROM n)
     INSERT INTO pull_counters VALUES ($1,$2,$3::int)`,
    [
      workspaceId,
      w.repoId,
      count,
      issuer,
      secret,
      JSON.stringify({ ...w.git.evidence, images: { [oid(1)]: ["secret/plan.md"] } }),
      JSON.stringify(w.git.evidence),
    ],
  );
  const compared: number[] = [];
  // Reads docs only, and opens nothing.
  const run = pullService(w.store, { iss: issuer, sub: "bob", emails: [] }, "main", async (items) => {
    compared.push(items.length);
    return (items as { history: Evidence[]; frozen: boolean }[]).map((item) =>
      item.history.some((e) => Object.values(e.images).flat().some((path) => path !== "docs/guide.md"))
        ? null
        : item.frozen
          ? { merged: false }
          : { evidence: w.git.evidence, patch: [], writable: false },
    );
  });
  const list = async (fields: Record<string, unknown> = {}) => (await run(undefined, { action: "list", ...fields })) as Page;
  const walk = async (fields: Record<string, unknown> = {}) => {
    const numbers: number[] = [];
    for (let before: number | null | undefined; before !== null; ) {
      const page: Page = await list({ ...fields, ...(before ? { before } : {}) });
      numbers.push(...page.items.map((item) => item.number));
      before = page.before;
    }
    return numbers;
  };
  const cost = async (action: () => Promise<unknown>) => {
    compared.length = 0;
    await action();
    return [...compared];
  };
  return { ...w, run, list, walk, cost };
}
const down = (from: number, keep: (n: number) => boolean = () => true) =>
  Array.from({ length: from }, (_, i) => from - i).filter(keep);

test("creating, closing and merging past 500 closed requests deletes nothing", async () => {
  const count = MAX_REPO_PULLS + 50;
  const w = await history(count);
  assert.equal((await w.open()).number, count + 1);
  await w.as("alice")(count + 1, { action: "close", revision: (await w.view(count + 1)).revision });
  assert.equal((await w.open()).number, count + 2);
  assert.deepEqual(await w.merge({ number: count + 2 }), { state: "merged" });

  assert.equal((await w.store.candidates()).length, count + 2);
  assert.deepEqual(await w.walk(), down(count + 2));
  const oldest = (await w.run(1, { action: "view" })) as { title: string; state: string };
  assert.deepEqual([oldest.title, oldest.state], ["Old 1", "merged"]);
  assert.deepEqual(((await w.run(1, { action: "diff" })) as { files: unknown }).files, [{ path: "docs/guide.md", diff: "+old" }]);
  assert.deepEqual((await w.list({ q: "Old 7" })).items.at(-1)?.number, 7);
});

test("the cost of a read does not grow with the history", async () => {
  const w = await history(600);
  assert.deepEqual(await w.cost(() => w.run(1, { action: "view" })), [1]);
  assert.deepEqual(await w.cost(() => w.list({ state: "open" })), []);
  const examined = (await w.cost(() => w.list())).reduce((sum, n) => sum + n, 0);
  assert.ok(examined >= MAX_LIST_TOTAL && examined < 2 * MAX_LIST_TOTAL, String(examined));
});

test("list pages stay exact when active and closed requests interleave", async () => {
  const w = await history(200);
  const pg = await shared();
  // Long-lived requests: some near the top, others far below the first pages.
  const active = [3, 90, 150, 199];
  await pg.query("UPDATE pull_requests SET state='open' WHERE repo_id=$1 AND number=ANY($2)", [w.repoId, active]);
  assert.deepEqual(await w.walk(), down(200));
  assert.deepEqual(await w.walk({ state: "open" }), [199, 150, 90, 3]);
  assert.deepEqual(await w.walk({ state: "closed" }), down(200, (n) => n % 10 === 0 && !active.includes(n)));
  assert.deepEqual((({ total, before }) => ({ total, before }))(await w.list()), { total: MAX_LIST_TOTAL, before: 171 });
  assert.deepEqual((({ total, before }) => ({ total, before }))(await w.list({ before: 41 })), { total: 40, before: 11 });
  assert.deepEqual((({ total, before }) => ({ total, before }))(await w.list({ before: 31 })), { total: 30, before: null });

  await pg.query("UPDATE pull_requests SET state='open' WHERE repo_id=$1 AND number>40", [w.repoId]);
  assert.equal((await w.list({ state: "open" })).total, 161);
  assert.deepEqual(await w.walk({ state: "open" }), down(200, (n) => n > 40 || n === 3));
});

test("a merge confirmed while listing is counted once", async () => {
  const w = await history(5);
  const { number, revision } = await w.open();
  const pull = (await w.store.candidates({ number }))[0];
  await w.store.claim(pull, "wendy", randomUUID(), "squash", oid(9));
  w.git.merged = true;
  const page = (await w.as("alice")(undefined, { action: "list" })) as Page;
  assert.deepEqual([page.total, page.items[0].number, page.items[0].state], [6, number, "merged"]);
  assert.equal((await w.store.candidates({ number }))[0].revision, revision);
});

test("a long hidden history leaves no trace in lists or direct reads", async () => {
  const hidden = (n: number) => n > 40;
  const w = await history(300, hidden);
  const alone = await history(40);
  const shape = ({ items, total, before }: Page) => ({ numbers: items.map((item) => item.number), total, before });
  for (const fields of [{}, { before: 25 }, { state: "closed" }, { q: "Old 299" }])
    assert.deepEqual(shape(await w.list(fields)), shape(await alone.list(fields)));
  assert.deepEqual(await w.walk(), down(40));

  // A hidden number and an unknown one, even beyond the integer range, both take one gateway comparison.
  for (const number of [300, 301, 9_999_999_999]) {
    assert.deepEqual(await w.cost(() => assert.rejects(w.run(number, { action: "view" }), notFound)), [1]);
  }
});
