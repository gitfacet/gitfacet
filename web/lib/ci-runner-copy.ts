export function ciRunnerCopy(managed: boolean, disabled: boolean) {
  if (managed) {
    return {
      description: "Each managed job runs in a fresh Fly microVM. Optionally connect your own GitHub organization for Actions billing. Its administrators can access runner workflows and logs. External pools run jobs on your own machines.",
      empty: "Managed Fly Machines (default)",
      installationHelp: "Switching providers leaves existing secrets behind. Deposit them again on the new provider.",
      clear: "Use managed Fly Machines",
    };
  }
  return {
    description: "CI jobs run on GitHub Actions in an organization you own, or on your own machines through external pools. GitHub bills that organization for Actions usage. Its administrators can access runner workflows and logs.",
    empty: disabled ? "No CI runner configured." :
      "No CI runner configured. Connect a GitHub runner organization below, or add an external pool, to run CI jobs.",
    installationHelp: "Changing or clearing the runner organization leaves existing secrets in the previous organization. Deposit them again in the new organization.",
    clear: "Clear runner",
  };
}

export function ciSecretsCopy(managed: boolean) {
  return managed
    ? "Secrets for managed Fly runners pass through GitFacet in memory over TLS to Fly Vault. Secrets for external pools and for your own GitHub runner organization are encrypted in your browser. None of them can be read back."
    : "Secret values are encrypted in your browser before they leave it. They cannot be read back, only replaced or deleted.";
}
