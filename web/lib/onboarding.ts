export type StepId = "workspace" | "team" | "done";

export type OnboardingFacts = {
  hasOrg: boolean;
  hasReadyRepo: boolean;
  teamSize: number;
};

export type Step = { id: StepId; label: string; status: "done" | "current" | "upcoming"; reachable: boolean };

export const STEPS: { id: StepId; label: string }[] = [
  { id: "workspace", label: "Workspace" },
  { id: "team", label: "Team" },
  { id: "done", label: "Connect" },
];

function complete(id: StepId, facts: OnboardingFacts): boolean {
  switch (id) {
    case "workspace": return facts.hasOrg;
    case "team": return facts.hasOrg && facts.teamSize > 1;
    case "done": return false;
  }
}

function reachable(id: StepId, facts: OnboardingFacts): boolean {
  return id === "workspace" || facts.hasOrg;
}

export function onboarding(facts: OnboardingFacts, requested?: string | null): { current: StepId; steps: Step[] } {
  const firstOpen = STEPS.find((step) => step.id !== "done" && !complete(step.id, facts))?.id ?? "done";
  const asked = STEPS.find((step) => step.id === requested)?.id;
  const current = asked && reachable(asked, facts) ? asked : firstOpen;
  return {
    current,
    steps: STEPS.map((step) => ({
      ...step,
      reachable: reachable(step.id, facts),
      status: step.id === current ? "current" : complete(step.id, facts) ? "done" : "upcoming",
    })),
  };
}
