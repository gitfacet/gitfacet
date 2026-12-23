//! M7: one CI job from a branch push to its log, against concurrent edits of `main`.
//!
//! The guards call the production `acl::workflow` functions on real parsed policies. The
//! invariants never do: they read the five booleans that generated those policies.
//!
//! A claim is two steps, as in production: `Verify` reads `main` once, then `Consume` is the
//! database compare-and-swap. An edit of `main` between the two is not seen by that claim.
use acl::{
    caller_can_view_run, can_identities_dispatch_job, job_log_scope_folders, parse_workflow,
    workflow_digest, Acl, JobSpec,
};
use stateright::{Model, Property};
use std::collections::BTreeSet;

const MAX_CHANGES: u8 = 3;
const DEADLINE: u8 = 1;
const WORKFLOW: &str = "app/.gitfacet/ci.yaml";

/// The parts of `main` that concurrent commits flip.
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Fact {
    PusherReads,
    ViewerReads,
    /// `STRIPE_KEY` is declared. `DEPLOY_TOKEN` always is.
    SecretDeclared,
    WorkflowEdited,
    /// The agent also reads `vault`, which neither the pusher nor the viewer can.
    AgentWidened,
}
const FACTS: [Fact; 5] = [
    Fact::PusherReads,
    Fact::ViewerReads,
    Fact::SecretDeclared,
    Fact::WorkflowEdited,
    Fact::AgentWidened,
];

/// A state of `main`, as a set of facts.
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Main(u8);
impl Main {
    const INITIAL: Main = Main(0b00111);
    pub fn has(self, fact: Fact) -> bool {
        self.0 & (1 << fact as u8) != 0
    }
    fn flip(self, fact: Fact) -> Main {
        Main(self.0 ^ (1 << fact as u8))
    }
}

#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Tenant {
    Acme,
    Globex,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Pool {
    Fly,
    External(u8),
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Runner {
    pub tenant: Tenant,
    pub pool: Pool,
}
const fn runner(tenant: Tenant, pool: Pool) -> Runner {
    Runner { tenant, pool }
}
/// Pool names are scoped by tenant, so two tenants may both have a pool 1.
const RUNNERS: [Runner; 5] = [
    runner(Tenant::Acme, Pool::Fly),
    runner(Tenant::Acme, Pool::External(1)),
    runner(Tenant::Acme, Pool::External(2)),
    runner(Tenant::Globex, Pool::Fly),
    runner(Tenant::Globex, Pool::External(1)),
];

#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Status {
    Skipped,
    Queued,
    Running,
    Completed,
    Refused,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Attempt {
    pub runner: Runner,
    /// `main` as read by this claim.
    pub read: Main,
    pub late: bool,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Job {
    pub status: Status,
    pub runner: Runner,
    pub dispatched: Main,
    pub started: Option<Attempt>,
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct State {
    pub main: Main,
    pub changes: u8,
    pub clock: u8,
    pub pushed: bool,
    pub job: Option<Job>,
    /// Verified claims that have not reached the database yet.
    pub claims: [Option<Attempt>; 2],
    pub consumptions: u8,
    pub callbacks: u8,
    pub log_leaked: bool,
    pub log_served: bool,
    pub revoked_before_consume: bool,
}

#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Action {
    PushBranch,
    Dispatch(Pool),
    CommitToMain(Fact),
    Tick,
    Verify(usize, Runner),
    Consume(usize),
    /// Closes a queued job whose deadline has passed.
    Reconcile,
    Callback,
    ReadLog,
}

/// Each guard can be removed to check that the invariants notice.
#[derive(Debug, Clone, Copy)]
pub struct Guards {
    pub compare_and_swap: bool,
    pub digest: bool,
    pub identities: bool,
    pub runner: bool,
    pub deadline: bool,
    pub live_log_rights: bool,
}
impl Guards {
    pub const ALL: Guards = Guards {
        compare_and_swap: true,
        digest: true,
        identities: true,
        runner: true,
        deadline: true,
        live_log_rights: true,
    };
}

struct Policy {
    acl: Acl,
    job: JobSpec,
    scope: BTreeSet<String>,
    names: Vec<String>,
}
impl Policy {
    fn new(main: Main) -> Policy {
        let grant = |fact, line: &'static str| if main.has(fact) { line } else { "" };
        let secret = format!(
            "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-ci: read\n{}{}secrets:\n  ci: [DEPLOY_TOKEN{}]\n",
            grant(Fact::PusherReads, "  pusher: read\n"),
            grant(Fact::ViewerReads, "  viewer: read\n"),
            grant(Fact::SecretDeclared, ", STRIPE_KEY"),
        );
        let vault = format!(
            "version: 2\ninherit: false\ngrants:\n  alice: admin\n{}",
            grant(Fact::AgentWidened, "  agent-ci: read\n")
        );
        let acl = Acl::from_files([
            (".org/identities.yaml", "version: 3\nidentities:\n  alice: {sub: a}\n  pusher: {sub: p}\n  viewer: {sub: v}\n  agent-ci: {type: service, sub: ci}\n"),
            (".permissions", "version: 2\ngrants: {alice: admin, pusher: read, viewer: read, agent-ci: read}\n"),
            ("app/prod/.permissions", secret.as_str()),
            ("vault/.permissions", vault.as_str()),
        ])
        .unwrap();
        let text = format!(
            "version: 1\njobs:\n  deploy: {{on: push:branch, as: agent-ci, secrets_from: app/prod, run: [{}]}}\n",
            if main.has(Fact::WorkflowEdited) { "./other.sh" } else { "./deploy.sh" }
        );
        let mut workflow = parse_workflow(WORKFLOW, &text, "app", &acl).unwrap();
        let job = workflow.jobs.remove("deploy").unwrap();
        Policy {
            scope: job_log_scope_folders(&acl, "app", &job),
            names: acl.perms["app/prod"]
                .folder
                .secrets_ci
                .iter()
                .cloned()
                .collect(),
            acl,
            job,
        }
    }
    fn authorizes(&self) -> bool {
        // Alice triggers. The pusher is recorded as the author of an unmerged commit.
        can_identities_dispatch_job(
            &self.acl,
            "app",
            &self.job,
            &["alice".into(), "pusher".into()],
        )
    }
    /// Fly receives secret bytes at launch, so its digest also binds the declared names.
    fn digest(&self, pool: Pool) -> (String, &[String]) {
        let names: &[String] = match pool {
            Pool::Fly => &self.names,
            Pool::External(_) => &[],
        };
        (workflow_digest(&self.job), names)
    }
}

/// Production verdicts for one state of `main`, or for a pair (dispatched, current).
struct Verdicts {
    authorized: bool,
    same_digest_fly: Vec<bool>,
    same_digest_external: Vec<bool>,
    scope_within: Vec<bool>,
    viewer_reads_scope: Vec<bool>,
    injects_revocable: bool,
}

pub struct CiLifecycle {
    guards: Guards,
    verdicts: Vec<Verdicts>,
}
impl CiLifecycle {
    pub fn new(guards: Guards) -> Self {
        let policies: Vec<Policy> = (0..1 << FACTS.len())
            .map(|m| Policy::new(Main(m)))
            .collect();
        let external = Pool::External(1);
        let verdicts = policies
            .iter()
            .map(|now| {
                let against =
                    |f: &dyn Fn(&Policy) -> bool| policies.iter().map(f).collect::<Vec<bool>>();
                Verdicts {
                    authorized: now.authorizes(),
                    same_digest_fly: against(&|was| was.digest(Pool::Fly) == now.digest(Pool::Fly)),
                    same_digest_external: against(&|was| {
                        was.digest(external) == now.digest(external)
                    }),
                    scope_within: against(&|was| now.scope.is_subset(&was.scope)),
                    viewer_reads_scope: against(&|was| {
                        caller_can_view_run(&now.acl, "app", &was.scope, "viewer")
                    }),
                    injects_revocable: now.names.iter().any(|n| n == "STRIPE_KEY"),
                }
            })
            .collect();
        Self { guards, verdicts }
    }
    fn at(&self, main: Main) -> &Verdicts {
        &self.verdicts[usize::from(main.0)]
    }
    /// The checks that read `main`. Their failure closes the job.
    fn main_accepts(&self, job: &Job, main: Main) -> bool {
        let (now, was) = (self.at(main), usize::from(job.dispatched.0));
        let same_digest = match job.runner.pool {
            Pool::Fly => now.same_digest_fly[was],
            Pool::External(_) => now.same_digest_external[was],
        };
        (!self.guards.digest || same_digest)
            && (!self.guards.identities || (now.authorized && now.scope_within[was]))
    }
    /// Whether the revocable secret reaches the workload of a started job.
    fn releases_revocable(&self, job: &Job, claim: &Attempt) -> bool {
        let source = match job.runner.pool {
            Pool::Fly => job.dispatched,
            Pool::External(_) => claim.read,
        };
        self.at(source).injects_revocable
    }
    fn started(state: &State) -> Option<(&Job, &Attempt)> {
        let job = state.job.as_ref()?;
        Some((job, job.started.as_ref()?))
    }
}

impl Model for CiLifecycle {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        vec![State {
            main: Main::INITIAL,
            changes: 0,
            clock: 0,
            pushed: false,
            job: None,
            claims: [None; 2],
            consumptions: 0,
            callbacks: 0,
            log_leaked: false,
            log_served: false,
            revoked_before_consume: false,
        }]
    }

    fn actions(&self, s: &State, actions: &mut Vec<Action>) {
        if s.changes < MAX_CHANGES {
            actions.extend(FACTS.map(Action::CommitToMain));
        }
        if s.clock <= DEADLINE {
            actions.push(Action::Tick);
        }
        if !s.pushed {
            actions.push(Action::PushBranch);
        }
        match &s.job {
            None if s.pushed => actions
                .extend([Pool::Fly, Pool::External(1), Pool::External(2)].map(Action::Dispatch)),
            None => {}
            Some(_) => {
                for slot in 0..s.claims.len() {
                    match s.claims[slot] {
                        None => actions.extend(RUNNERS.map(|r| Action::Verify(slot, r))),
                        Some(_) => actions.push(Action::Consume(slot)),
                    }
                }
                actions.extend([Action::Reconcile, Action::Callback, Action::ReadLog]);
            }
        }
    }

    fn next_state(&self, s: &State, action: Action) -> Option<State> {
        let mut n = s.clone();
        match action {
            Action::PushBranch => n.pushed = true,
            Action::CommitToMain(fact) => {
                n.main = s.main.flip(fact);
                n.changes += 1;
            }
            Action::Tick => n.clock += 1,
            Action::Dispatch(pool) => {
                let status = if self.at(s.main).authorized {
                    Status::Queued
                } else {
                    Status::Skipped
                };
                // The deadline counts from the dispatch.
                n.clock = 0;
                n.job = Some(Job {
                    status,
                    runner: runner(Tenant::Acme, pool),
                    dispatched: s.main,
                    started: None,
                });
            }
            Action::Verify(slot, claimant) => {
                let job = n.job.as_mut()?;
                let late = s.clock > DEADLINE;
                if job.status != Status::Queued
                    || (self.guards.deadline && late)
                    || (self.guards.runner && claimant != job.runner)
                {
                    return None;
                }
                if self.main_accepts(job, s.main) {
                    n.claims[slot] = Some(Attempt {
                        runner: claimant,
                        read: s.main,
                        late,
                    });
                } else {
                    job.status = Status::Refused;
                }
            }
            Action::Consume(slot) => {
                let claim = n.claims[slot].take()?;
                let job = n.job.as_mut()?;
                if !self.guards.compare_and_swap || job.status == Status::Queued {
                    job.status = Status::Running;
                    job.started = Some(claim);
                    n.consumptions += 1;
                    n.revoked_before_consume |=
                        !s.main.has(Fact::SecretDeclared) && self.releases_revocable(job, &claim);
                }
            }
            Action::Reconcile => {
                let job = n.job.as_mut()?;
                if job.status != Status::Queued || s.clock <= DEADLINE {
                    return None;
                }
                job.status = Status::Refused;
            }
            Action::Callback => {
                let job = n.job.as_mut()?;
                if job.status != Status::Running {
                    return None;
                }
                job.status = Status::Completed;
                n.callbacks += 1;
            }
            Action::ReadLog => {
                let job = s.job.as_ref()?;
                if !matches!(job.status, Status::Running | Status::Completed) {
                    return None;
                }
                let allowed = self.at(s.main).viewer_reads_scope[usize::from(job.dispatched.0)];
                if self.guards.live_log_rights && !allowed {
                    return None;
                }
                n.log_served = true;
                n.log_leaked |=
                    !s.main.has(Fact::ViewerReads) || (job.dispatched.has(Fact::AgentWidened));
            }
        }
        (n != *s).then_some(n)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("a_job_is_consumed_at_most_once", |_, s| {
                s.consumptions <= 1 && s.callbacks <= 1
            }),
            Property::<Self>::always("no_secret_revoked_from_the_main_it_read", |m, s| {
                Self::started(s).is_none_or(|(job, claim)| {
                    claim.read.has(Fact::SecretDeclared) || !m.releases_revocable(job, claim)
                })
            }),
            Property::<Self>::always("only_the_bound_tenant_and_pool_start_a_job", |_, s| {
                Self::started(s).is_none_or(|(job, claim)| claim.runner == job.runner)
            }),
            Property::<Self>::always("the_started_job_is_the_dispatched_job", |_, s| {
                Self::started(s).is_none_or(|(job, claim)| {
                    claim.read.has(Fact::WorkflowEdited) == job.dispatched.has(Fact::WorkflowEdited)
                })
            }),
            Property::<Self>::always("every_pusher_reads_all_the_agent_reads", |_, s| {
                let covered =
                    |main: Main| main.has(Fact::PusherReads) && !main.has(Fact::AgentWidened);
                Self::started(s)
                    .is_none_or(|(job, claim)| covered(job.dispatched) && covered(claim.read))
            }),
            Property::<Self>::always("an_expired_job_never_starts", |_, s| {
                Self::started(s).is_none_or(|(_, claim)| !claim.late)
            }),
            Property::<Self>::always("logs_need_current_rights_on_the_whole_scope", |_, s| {
                !s.log_leaked
            }),
            Property::<Self>::sometimes("a_job_completes_and_its_log_is_served", |_, s| {
                s.log_served && s.callbacks == 1
            }),
            Property::<Self>::sometimes("a_dispatch_is_skipped", |_, s| {
                s.job.is_some_and(|job| job.status == Status::Skipped)
            }),
            Property::<Self>::sometimes("a_drifted_claim_closes_the_job", |_, s| {
                s.clock == 0 && s.job.is_some_and(|job| job.status == Status::Refused)
            }),
            Property::<Self>::sometimes("a_replay_loses_the_race", |_, s| {
                s.consumptions == 1 && s.claims.iter().any(Option::is_some)
            }),
            // Residual windows, kept reachable so that nobody mistakes them for guarantees.
            Property::<Self>::sometimes("residual_revocation_after_the_claim_read_main", |_, s| {
                s.revoked_before_consume
            }),
            Property::<Self>::sometimes("residual_agent_widened_while_the_job_runs", |_, s| {
                s.log_served
                    && s.main.has(Fact::AgentWidened)
                    && s.job.is_some_and(|job| job.status == Status::Running)
            }),
        ]
    }

    fn within_boundary(&self, s: &State) -> bool {
        // Bounds the search when the compare-and-swap is removed.
        s.consumptions <= 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stateright::Checker;

    #[test]
    fn guarded_lifecycle_is_safe() {
        let checker = CiLifecycle::new(Guards::ALL)
            .checker()
            .threads(4)
            .spawn_bfs()
            .join();
        checker.assert_properties();
        println!("M7: {} unique states", checker.unique_state_count());
        assert!(checker.unique_state_count() > 10_000);
    }

    #[test]
    fn each_guard_is_necessary() {
        let all = Guards::ALL;
        for (guards, broken) in [
            (
                Guards {
                    compare_and_swap: false,
                    ..all
                },
                "a_job_is_consumed_at_most_once",
            ),
            (
                Guards {
                    digest: false,
                    ..all
                },
                "no_secret_revoked_from_the_main_it_read",
            ),
            (
                Guards {
                    digest: false,
                    ..all
                },
                "the_started_job_is_the_dispatched_job",
            ),
            (
                Guards {
                    identities: false,
                    ..all
                },
                "every_pusher_reads_all_the_agent_reads",
            ),
            (
                Guards {
                    runner: false,
                    ..all
                },
                "only_the_bound_tenant_and_pool_start_a_job",
            ),
            (
                Guards {
                    deadline: false,
                    ..all
                },
                "an_expired_job_never_starts",
            ),
            (
                Guards {
                    live_log_rights: false,
                    ..all
                },
                "logs_need_current_rights_on_the_whole_scope",
            ),
        ] {
            let checker = CiLifecycle::new(guards)
                .checker()
                .finish_when(stateright::HasDiscoveries::AnyOf([broken].into()))
                .spawn_bfs()
                .join();
            assert!(
                checker.discovery(broken).is_some(),
                "{guards:?} hides {broken}"
            );
        }
    }
}
