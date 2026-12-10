import "server-only";
import { NextResponse } from "next/server";
import type { CookieOp } from "@/lib/github-install";

/** Public origin of the site: APP_URL, otherwise the request origin (development). */
export function appOrigin(req: Request): string {
  return process.env.APP_URL ? new URL(process.env.APP_URL).origin : new URL(req.url).origin;
}

export function redirectWithCookies(req: Request, to: string, cookies: CookieOp[]): NextResponse {
  const res = NextResponse.redirect(new URL(to, appOrigin(req)), 303);
  for (const c of cookies) {
    res.cookies.set({ name: c.name, value: c.value, maxAge: c.maxAge, path: c.path, httpOnly: true, secure: true, sameSite: "lax" });
  }
  res.headers.set("Cache-Control", "no-store");
  return res;
}

export function jsonNoStore(body: unknown, status = 200): NextResponse {
  return NextResponse.json(body, { status, headers: { "Cache-Control": "no-store" } });
}

export function readCookie(req: Request, name: string): string | null {
  for (const part of (req.headers.get("cookie") ?? "").split(";")) {
    const i = part.indexOf("=");
    if (i > 0 && part.slice(0, i).trim() === name) return decodeURIComponent(part.slice(i + 1).trim());
  }
  return null;
}
