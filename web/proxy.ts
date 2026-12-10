import { clerkMiddleware, createRouteMatcher } from "@clerk/nextjs/server";

// Échec fermé (SEC-24.1) : toute page et toute route passe par Clerk et exige une session,
// sauf les pages de connexion et d'inscription.
// Also public: the home page (/home) and the entry point (/), which sends signed-out visitors to
// /home and signed-in users to their workspace (app/page.tsx).
const isPublic = createRouteMatcher(["/", "/home", "/sign-in(.*)", "/sign-up(.*)", "/sso-callback(.*)", "/docs(.*)", "/llms.txt"]);

export default clerkMiddleware(async (auth, req) => {
  if (!isPublic(req)) await auth.protect();
});

// Hors du filtre Clerk, chacune avec sa propre authentification :
// - api/internal : secret partagé avec la passerelle (INTERNAL_API_SECRET) ;
// - api/github/webhook : signature HMAC de GitHub ;
// - api/health : public, contrôle de santé de Railway et de la passerelle.
// Les fichiers statiques et _next sont exclus aussi.
export const config = {
  matcher: [
    "/((?!_next|api/internal|api/github/webhook|api/health|[^?]*\\.(?:html?|css|js(?!on)|jpe?g|webp|png|gif|svg|ttf|woff2?|ico|csv|docx?|xlsx?|zip|webmanifest)).*)",
    "/(api(?!/internal|/github/webhook|/health)|trpc)(.*)",
  ],
};
