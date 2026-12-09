import { clerkMiddleware } from "@clerk/nextjs/server";

// Session Clerk pour le front ; la protection se fait page par page (auth.protect()).
// Les routes /api/internal/* sont exclues du matcher : elles sont appelées par la
// passerelle avec un secret partagé (INTERNAL_API_SECRET), pas par un navigateur.
export default clerkMiddleware();

export const config = {
  matcher: [
    "/((?!_next|api/internal|[^?]*\\.(?:html?|css|js(?!on)|jpe?g|webp|png|gif|svg|ttf|woff2?|ico|csv|docx?|xlsx?|zip|webmanifest)).*)",
    "/(api(?!/internal)|trpc)(.*)",
  ],
};
