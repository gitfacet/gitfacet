/** An authenticated gateway write failed before GitHub could be touched by the web app. */
export class GatewayWriteError extends Error {
  status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = "GatewayWriteError";
    this.status = status;
  }
}

/** Environment passed to every authenticated Git subprocess. Git reads http.extraHeader through
 * the GIT_CONFIG_* environment protocol, not through a GIT_HTTP_EXTRAHEADER variable. */
export function gitEnvironment(auth?: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_TERMINAL_PROMPT: "0",
    ...(auth
      ? {
          GIT_CONFIG_COUNT: "1",
          GIT_CONFIG_KEY_0: "http.extraHeader",
          GIT_CONFIG_VALUE_0: auth,
        }
      : {}),
  };
}

export function ensureGatewayParent(expected: string, actual: string): void {
  if (expected !== actual) throw new GatewayWriteError(409, "The upstream branch changed while this write was being prepared.");
}

export function classifyGatewayOutput(output: string): { status: number; message: string } {
  if (/protected branch|rule violation|ruleset|pull request|status check|required review|signed commit|push declined/i.test(output)) {
    return { status: 409, message: "The upstream branch is protected by a branch protection rule or ruleset." };
  }
  if (/\b(409)\b|:\s*fast-forward:|main changed during the push|fetch first|non-fast-forward|stale|conflict/i.test(output)) {
    return { status: 409, message: "The upstream branch changed before the gateway write completed." };
  }
  if (/:\s*rate-limit:|rate limit|too many pushes|the upstream repository did not accept the push|\b(5\d\d)\b|unavailable|timed out|could not resolve|connection refused/i.test(output)) {
    return { status: 503, message: "The GitFacet gateway could not complete the write." };
  }
  if (/\b(401|403)\b|authentication failed|invalid username or password|access denied|permission denied|not authorized|unauthorized|refused|denied/i.test(output)) {
    return { status: 403, message: "The GitFacet gateway refused this write." };
  }
  return { status: 503, message: "The GitFacet gateway could not complete the write." };
}
