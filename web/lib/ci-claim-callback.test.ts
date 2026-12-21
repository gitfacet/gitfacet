import test from "node:test";
import assert from "node:assert/strict";
import { callbackCiJob, CiCallbackRefused } from "./ci-callback-service.ts";
const run: any = { status: "running", started_at: new Date(0), timeout_minutes: 5, job_id: "01AR3NDEKTSV4RRFFQ69G5FAVX" };
test("callback consumes a bearer once and charges elapsed minutes", async () => {
  let done = 0;
  const deps = { loadRunningByHash: async () => run, complete: async (_r: any, c: string, used: number) => { done++; assert.equal(c, "success"); assert.equal(used, 1); return true; }, now: () => new Date(30_000) };
  assert.deepEqual(await callbackCiJob(deps, "Bearer token", "success"), { ok: true });
  assert.equal(done, 1);
  await assert.rejects(() => callbackCiJob({ ...deps, loadRunningByHash: async () => null }, "Bearer token", "success"), CiCallbackRefused);
});
