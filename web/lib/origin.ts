/** Public origin of the site: APP_URL, otherwise the request origin (development). */
export function publicOrigin(request: Request, env: NodeJS.ProcessEnv = process.env): string {
  const raw = env.APP_URL?.trim();
  return raw ? new URL(raw).origin : new URL(request.url).origin;
}
