// Admin onboarding: workspace → GitHub → repositories → team → done.
// The current step is derived from data (Clerk organization, installations, repos, team):
// nothing is stored, so you always resume where you left off.

export type StepId = "workspace" | "github" | "repos" | "team" | "done";

export type OnboardingFacts = {
  hasOrg: boolean;
  installations: number;
  enabledRepos: number;
  /** Members + pending invitations. */
  teamSize: number;
};

export type Step = { id: StepId; label: string; status: "done" | "current" | "upcoming"; reachable: boolean };

export const STEPS: { id: StepId; label: string }[] = [
  { id: "workspace", label: "Workspace" },
  { id: "github", label: "GitHub" },
  { id: "repos", label: "Repositories" },
  { id: "team", label: "Team" },
  { id: "done", label: "Done" },
];

function complete(id: StepId, f: OnboardingFacts): boolean {
  switch (id) {
    case "workspace":
      return f.hasOrg;
    case "github":
      return f.installations > 0;
    case "repos":
      return f.enabledRepos > 0;
    case "team":
      return f.teamSize > 1;
    case "done":
      return false;
  }
}

function reachable(id: StepId, f: OnboardingFacts): boolean {
  switch (id) {
    case "workspace":
      return true;
    case "github":
      return f.hasOrg;
    case "repos":
      return f.hasOrg && f.installations > 0;
    case "team":
    case "done":
      return f.hasOrg && f.enabledRepos > 0;
  }
}

/** First unfinished step; a requested step wins when it's reachable. */
export function onboarding(f: OnboardingFacts, requested?: string | null): { current: StepId; steps: Step[] } {
  const firstOpen = STEPS.find((s) => s.id !== "done" && !complete(s.id, f))?.id ?? "done";
  const asked = STEPS.find((s) => s.id === requested)?.id;
  const current = asked && reachable(asked, f) ? asked : firstOpen;
  return {
    current,
    steps: STEPS.map((s) => ({
      ...s,
      reachable: reachable(s.id, f),
      status: s.id === current ? "current" : complete(s.id, f) ? "done" : "upcoming",
    })),
  };
}
