import { resolve, type RepoModel } from "../acl.ts";
import { foldersReadableBy, workflowDigest, type CiJob } from "../ci-workflow.ts";
import type { CiJobGrant } from "../gateway-facet.ts";
import type { DispatchInput } from "../ci-dispatch.ts";

// Only for complete fixture repositories. Production receives this decision from Rust.
export function fixtureGrant(model: RepoModel, job: CiJob, dir: string, trigger: string, pushers: string[]): CiJobGrant {
  const agent = job.as;
  const machine = model.org.directory?.find(entry => entry.name === agent && entry.type === "service");
  const scope = [...new Set([dir, ...foldersReadableBy(model, agent)])];
  const canRead = (name: string) => scope.every(folder => resolve(model, name, folder, "dir").role !== "none");
  if (!machine?.sub || !canRead(trigger) || !canRead(agent)) throw new Error("no gateway grant");
  return { trigger, agent, scope, machine_id: machine.sub, digest: workflowDigest(job), pushers: pushers.filter(canRead) };
}

export function fixtureDispatch(input: Omit<DispatchInput, "grant">): DispatchInput {
  const pushers = (input.branchPushers ?? []).map(row => row.pusher_identity);
  try {
    return { ...input, grant: fixtureGrant(input.model, input.job, input.workflowDir, input.triggerIdentity, pushers) };
  } catch {
    // Exercise the runtime refusal for a gateway response without this job.
    return { ...input, grant: undefined! };
  }
}
