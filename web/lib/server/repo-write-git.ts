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
