import "server-only";
import { AUTH_IP_HEADER } from "@/lib/client-ip";
import { authRateLimit } from "@/lib/rate-limit";
import { rateLimits } from "@/lib/server/rate-limit";
import { AsyncLocalStorage } from "node:async_hooks";
import { randomBytes } from "node:crypto";
import { betterAuth } from "better-auth";
import { APIError, createAuthMiddleware, getSessionFromCtx } from "better-auth/api";
import { nextCookies } from "better-auth/next-js";
import { emailOTP, jwt, organization } from "better-auth/plugins";
import { oauthDeviceAuthorization, oauthProvider } from "@better-auth/oauth-provider";
import { dash, sendEmail } from "@better-auth/infra";
import { getPool, query } from "@/lib/server/db";
import { apiV1ResourceOf } from "@/lib/api-v1-auth";
import { mcpResourceWorkspace } from "@/lib/mcp";
import { publicOrigin } from "@/lib/origin";
import { membershipAudit } from "@/lib/audit-membership";
import { auditOrgAction } from "@/lib/server/audit-request";
import { sendSmtp, smtpEnabled } from "@/lib/server/mailer";
import { enrollmentEmail, invitationEmail, otpEmail, type EmailMessage } from "@/lib/email";
import { deliverEmail, emailBackend, emailFailure, type EmailBackend } from "@/lib/email-delivery";
import { socialProvidersConfig } from "@/lib/social-providers";
import { ENROLLMENT_DAYS, INVITE_ONLY_MESSAGE, mayCreateWorkspace } from "@/lib/enrollment";
import { claimEnrollment, ENROLLMENT_METADATA_KEY, enrollmentOfWorkspace, hasPendingEnrollment, isPlatformAdminUser, recordEnrolledWorkspace, releaseEnrollmentIfUncreated } from "@/lib/server/enrollment";
import { store } from "@/lib/server/store";
import { notifyPendingAccount, watchEmailVerification } from "@/lib/server/verified-accounts";
import { slugify } from "@/lib/github-install";
import {
  EnrollmentRequiredError,
  normalizeOrgHandle,
  OrgHandleValidationError,
  prepareOrganizationCreation,
  recordClaimedEnrollmentForRollback,
  runWithEnrollmentRollback,
} from "@/lib/org-handle";
import { oidcIdTokenClaims, requireActiveWorkspaceMembership, trustedAccountLinkingProviders } from "@/lib/oauth-membership";

// Better Auth runs inside the web app, on the app's Postgres (migration 0005). The app is also the
// OIDC issuer at <APP_URL>/api/auth for the gateway, gfct and MCP clients (change switch-to-better-auth):
// - RS256 keys at /api/auth/jwks, so the gateway's checks (RS256 only) are unchanged;
// - ID tokens carry email and email_verified and live one hour;
// - users are `user_…`, organizations `org_…` (the shapes the gateway and tenant resolver expect).

export const APP_NAME = "GitFacet";

/** Public origin of the web app, without trailing slash. */
export function appUrl(): string {
  return (process.env.BETTER_AUTH_URL || process.env.APP_URL || "http://localhost:3100").replace(/\/+$/, "");
}

/** OIDC issuer: the app's Better Auth base path. */
export const issuerUrl = () => `${appUrl()}/api/auth`;

/** Public OAuth client id of the gfct CLI, seeded by migration 0005 as a trusted native client. */
export const GFCT_CLIENT_ID = "gfct";

/** Audience of control-plane tokens (/api/v1, lib/api-v1-auth.ts). */
export const apiV1Resource = () => apiV1ResourceOf(appUrl());

/** Whether Better Auth still has an active workspace membership for this user. */
export async function hasActiveWorkspaceMembership(userId: string): Promise<boolean> {
  const { rows } = await query<{ id: string }>(`SELECT id FROM "member" WHERE "userId" = $1 LIMIT 1`, [userId]);
  return rows.length > 0;
}

/** Better Auth organization handles are checked case-insensitively for public URL safety. */
export async function hasOrganizationSlug(slug: string): Promise<boolean> {
  const { rows } = await query(`SELECT 1 FROM "organization" WHERE lower("slug") = lower($1) LIMIT 1`, [slug]);
  return rows.length > 0;
}

/** Runs an auth POST handler so any uncreated claimed enrollment is released on definitive rejection. */
export function runAuthPostWithEnrollmentRollback<T>(fn: () => Promise<T>): Promise<T> {
  return runWithEnrollmentRollback(fn, {
    releaseEnrollment: releaseEnrollmentIfUncreated,
    isHandleTaken: async (slug) =>
      !!(await store.getWorkspaceBySlug(slug)) || (await hasOrganizationSlug(slug)),
  });
}

const invitationEmailOff = new AsyncLocalStorage<true>();

/** Runs `fn` with invitation emails off: Better Auth has no per-invitation switch, only the global sender. */
export function withoutInvitationEmail<T>(fn: () => Promise<T>): Promise<T> {
  return invitationEmailOff.run(true, fn);
}

const actingUser = new AsyncLocalStorage<string>();

/**
 * Runs `fn` with Better Auth's organization endpoints acting as `userId`, without a browser session.
 * For callers another check has identified (/api/v1 bearer tokens). Better Auth still reads that
 * person's role from the database and applies its own permissions, limits, emails and audit hooks.
 */
export function actingAs<T>(userId: string, fn: () => Promise<T>): Promise<T> {
  return actingUser.run(userId, fn);
}

/** Gives the endpoints called inside `actingAs` their session. No HTTP request can set one. */
function actingUserSession() {
  return {
    id: "acting-user-session",
    hooks: {
      before: [
        {
          matcher: (context: { path?: string }) => actingUser.getStore() !== undefined && (context.path?.startsWith("/organization/") ?? false),
          handler: createAuthMiddleware(async (ctx) => {
            const userId = actingUser.getStore()!;
            const user = await ctx.context.internalAdapter.findUserById(userId);
            if (!user) throw APIError.fromStatus("UNAUTHORIZED");
            return { context: { context: { session: { user, session: { userId, activeOrganizationId: null } } } } };
          }),
        },
      ],
    },
  };
}

/** Better Auth hook guarding the browser consent endpoint, including direct API calls. */
function workspaceMembershipGuard() {
  return {
    id: "workspace-membership-guard",
    hooks: {
      before: [
        {
          matcher: (context: { path?: string }) => context.path === "/oauth2/consent",
          handler: createAuthMiddleware(async (ctx) => {
            const session = await getSessionFromCtx(ctx);
            if (!session) throw APIError.fromStatus("UNAUTHORIZED", { message: "A signed-in session is required" });
            try {
              await requireActiveWorkspaceMembership(session.user.id, hasActiveWorkspaceMembership);
            } catch {
              throw APIError.fromStatus("FORBIDDEN", { message: "Active workspace membership required" });
            }
          }),
        },
      ],
    },
  };
}

/** Makes `identifier` a resource the OAuth server issues tokens for; it answers `invalid_target` for any other. */
async function registerOauthResource(identifier: string, name: string): Promise<void> {
  await query(
    `INSERT INTO "oauthResource" ("id", "identifier", "name", "dpopBoundAccessTokensRequired", "disabled", "policyVersion", "createdAt", "updatedAt")
     VALUES ($1, $2, $3, false, false, 1, now(), now())
     ON CONFLICT ("identifier") DO NOTHING`,
    [newId("oauthResource"), identifier, name],
  );
}

/**
 * Registers a resource with the OAuth server the first time a client asks for a token for it:
 * - a workspace's MCP resource (`<origin>/<workspace>/mcp`). Workspaces come and go, so rows cannot
 *   be seeded once at startup. Only existing workspaces are registered; anything else keeps failing;
 * - the control-plane API (`<origin>/api/v1`), for gfct only. Any app may register itself as a
 *   client, and none of those may get a token that manages workspaces. /api/v1 checks the token's
 *   client again (lib/api-v1-auth.ts tokenIdentity).
 */
function oauthResourceRegistrar() {
  return {
    id: "oauth-resource-registrar",
    hooks: {
      before: [
        {
          matcher: (context: { path?: string }) => context.path?.startsWith("/oauth2/") ?? false,
          handler: createAuthMiddleware(async (ctx) => {
            // Query and body are both read, so that neither can hide a resource from the check below.
            const sources = [ctx.query, ctx.body] as ({ resource?: unknown; client_id?: unknown } | undefined)[];
            const clients = sources.flatMap((s) => s?.client_id ?? []);
            const origin = publicOrigin(new Request(appUrl()));
            for (const resource of sources.flatMap((s) => s?.resource ?? [])) {
              if (resource === apiV1Resource()) {
                if (!clients.length || clients.some((c) => c !== GFCT_CLIENT_ID)) {
                  throw new APIError("BAD_REQUEST", { error: "invalid_target", error_description: "This client cannot use this resource" });
                }
                await registerOauthResource(resource, "GitFacet API");
                continue;
              }
              const slug = mcpResourceWorkspace(resource, origin);
              if (!slug) continue;
              const { rows } = await query(`SELECT 1 FROM workspaces WHERE slug = $1`, [slug.toLowerCase()]);
              if (!rows.length) continue;
              await registerOauthResource(resource as string, `MCP ${slug}`);
            }
          }),
        },
      ],
    },
  };
}

const ID_PREFIX: Record<string, string> = { user: "user_", organization: "org_" };

/** A new row id, in the shape every other Better Auth id has. */
export function newId(model: string): string {
  return `${ID_PREFIX[model] ?? ""}${randomBytes(18).toString("base64url").replace(/[-_]/g, "").slice(0, 24).padEnd(24, "0")}`;
}

/**
 * Email, first match wins (lib/email-delivery.ts logs and throws every failure, never falls back):
 * 1. SMTP relay (Resend by default) when SMTP_PASSWORD is set, with our own message bodies;
 * 2. Better Auth Infrastructure templates when BETTER_AUTH_API_KEY is set;
 * 3. otherwise logged in development (codes and links show in the server output), refused in production.
 */
async function deliver(what: string, to: string, message: EmailMessage, sendInfra: () => Promise<unknown>, devLine: string): Promise<void> {
  let backend: EmailBackend;
  try {
    backend = emailBackend({ smtp: smtpEnabled(), betterAuthApiKey: process.env.BETTER_AUTH_API_KEY });
  } catch (e) {
    // SMTP_PASSWORD set without a valid EMAIL_FROM or SMTP_PORT.
    throw emailFailure(what, to, e instanceof Error ? e.message : String(e));
  }
  await deliverEmail(
    {
      what,
      to,
      devLine,
      backend,
      production: process.env.NODE_ENV === "production",
      logEmails: process.env.GITFACET_LOG_EMAILS === "1",
    },
    { smtp: () => sendSmtp(to, message), betterAuth: sendInfra },
  );
}

/**
 * Emails a GitFacet enrollment: the link lets `to` create an account and one workspace. Without
 * an email service (development) the link is logged; the admin console shows it too.
 */
export async function sendEnrollmentEmail(to: string, link: string, inviter: { name: string; email: string }): Promise<void> {
  const inviterName = inviter.name || inviter.email;
  await deliver(
    "enrollment",
    to,
    enrollmentEmail(APP_NAME, { link, inviter: inviterName, expiresDays: ENROLLMENT_DAYS }),
    () =>
      sendEmail({
        template: "application-invite",
        to,
        variables: { inviteLink: link, inviterName, inviterEmail: inviter.email, inviteeEmail: to, appName: APP_NAME, expirationDays: String(ENROLLMENT_DAYS) },
      }),
    link,
  );
}

/** Organization metadata as an object: Better Auth passes it parsed, the column stores JSON text. */
function metadataObject(raw: unknown): Record<string, unknown> {
  if (typeof raw === "string") {
    try {
      const parsed: unknown = JSON.parse(raw);
      return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : {};
    } catch {
      return {};
    }
  }
  return raw && typeof raw === "object" && !Array.isArray(raw) ? (raw as Record<string, unknown>) : {};
}

function plugins() {
  const list = [
    organization({
      // Anyone may have an account, but a workspace needs a GitFacet enrollment (or a GitFacet
      // admin). The enrollment is used up in beforeCreateOrganization, atomically.
      allowUserToCreateOrganization: async (user) =>
        mayCreateWorkspace({ emailVerified: user.emailVerified, platformAdmin: await isPlatformAdminUser(user.id, user.emailVerified), pendingEnrollment: await hasPendingEnrollment(user.email) }),
      organizationHooks: {
        async beforeCreateOrganization({ organization, user }) {
          let prepared: { slug: string; metadata: Record<string, unknown> };
          try {
            prepared = await prepareOrganizationCreation(
              {
                slug: organization.slug ?? "",
                userId: user.id,
                email: user.email,
                emailVerified: user.emailVerified,
                metadata: metadataObject(organization.metadata),
                enrollmentMetadataKey: ENROLLMENT_METADATA_KEY,
              },
              {
                lookup: {
                  getWorkspaceBySlug: store.getWorkspaceBySlug.bind(store),
                  hasOrganizationSlug,
                },
                isPlatformAdminUser,
                claimEnrollment,
                onEnrollmentClaimed: recordClaimedEnrollmentForRollback,
              },
            );
          } catch (error) {
            if (error instanceof OrgHandleValidationError) {
              if (error.kind === "taken") {
                throw new APIError("CONFLICT", { code: "slug_taken", message: "That organization handle is already taken." });
              }
              const reason = error.problem;
              const detail = reason ? ` (${reason.replaceAll("_", " ")})` : "";
              throw new APIError("BAD_REQUEST", { code: "invalid_slug", message: `Choose a valid organization handle${detail}.` });
            }
            if (error instanceof EnrollmentRequiredError) {
              throw new APIError("FORBIDDEN", { message: INVITE_ONLY_MESSAGE });
            }
            throw error;
          }
          // The workspace carries the enrollment it used, so the two are tied by id, not by timing.
          return { data: { ...organization, slug: prepared.slug, metadata: prepared.metadata } };
        },
        async afterCreateOrganization({ organization }) {
          const enrollmentId = metadataObject(organization.metadata)[ENROLLMENT_METADATA_KEY];
          if (typeof enrollmentId === "string") await recordEnrolledWorkspace(enrollmentId, organization.id);
          const slug = normalizeOrgHandle(organization.slug ?? "") || slugify(organization.name, organization.id);
          await store.upsertWorkspace(organization.id, slug, organization.name);
        },
        // An update replaces the metadata wholesale: keep the enrollment marker as it was stored.
        async beforeUpdateOrganization({ organization, member }) {
          if (!organization.metadata) return;
          const { [ENROLLMENT_METADATA_KEY]: _forged, ...metadata } = metadataObject(organization.metadata);
          const stored = await enrollmentOfWorkspace(member.organizationId);
          return { data: { ...organization, metadata: stored ? { ...metadata, [ENROLLMENT_METADATA_KEY]: stored } : metadata } };
        },
      },
      creatorRole: "owner",
      invitationExpiresIn: 7 * 24 * 3600,
      async sendInvitationEmail(data) {
        if (invitationEmailOff.getStore()) return;
        const link = `${appUrl()}/accept-invitation/${encodeURIComponent(data.id)}`;
        await deliver(
          "invitation",
          data.email,
          invitationEmail(APP_NAME, {
            link,
            inviter: data.inviter.user.name || data.inviter.user.email,
            organization: data.organization.name,
            role: data.role,
            expiresDays: 7,
          }),
          () =>
            sendEmail({
              template: "invitation",
              to: data.email,
              variables: {
                inviteLink: link,
                inviterName: data.inviter.user.name || data.inviter.user.email,
                inviterEmail: data.inviter.user.email,
                organizationName: data.organization.name,
                role: data.role,
                appName: APP_NAME,
                expirationDays: "7",
              },
            }),
          link,
        );
      },
    }),
    emailOTP({
      otpLength: 6,
      expiresIn: 600,
      // Password accounts confirm their email with a code (the gateway only trusts verified emails).
      sendVerificationOnSignUp: true,
      overrideDefaultEmailVerification: true,
      async sendVerificationOTP({ email, otp, type }) {
        await deliver(
          `${type} code`,
          email,
          otpEmail(APP_NAME, type, otp, 10),
          () =>
            type === "sign-in"
              ? sendEmail({ template: "sign-in-otp", to: email, variables: { otpCode: otp, userEmail: email, appName: APP_NAME, expirationMinutes: "10" } })
              : type === "forget-password"
                ? sendEmail({ template: "reset-password-otp", to: email, variables: { otpCode: otp, userEmail: email, appName: APP_NAME, expirationMinutes: "10" } })
                : sendEmail({ template: "verify-email-otp", to: email, variables: { otpCode: otp, userEmail: email, appName: APP_NAME, expirationMinutes: "10" } }),
          otp,
        );
      },
    }),
    jwt({ jwks: { keyPairConfig: { alg: "RS256", modulusLength: 2048 } } }),
    workspaceMembershipGuard(),
    actingUserSession(),
    membershipAudit(auditOrgAction),
    oauthResourceRegistrar(),
    oauthProvider({
      scopes: ["openid", "profile", "email", "offline_access", "pulls:write"],
      clientRegistrationDefaultScopes: ["openid", "profile", "email", "offline_access"],
      clientRegistrationAllowedScopes: ["pulls:write"],
      loginPage: "/sign-in",
      consentPage: "/oauth/consent",
      accessTokenExpiresIn: 3600,
      idTokenExpiresIn: 3600,
      m2mAccessTokenExpiresIn: 3600,
      cachedTrustedClients: new Set([GFCT_CLIENT_ID]),
      // MCP clients (Claude and others) register themselves (RFC 7591).
      allowDynamicClientRegistration: true,
      allowUnauthenticatedClientRegistration: true,
      // Self-registered clients cannot be linked to resources ahead of time, so any client may ask
      // for a token for a workspace's MCP resource. The token is bound to that one workspace (aud),
      // and the MCP route still requires membership of it (lib/mcp.ts authenticateMcpRequest).
      enforcePerClientResources: false,
      // The gateway reads the person from the ID token: email and email_verified must be in it.
      customIdTokenClaims: ({ user }) => (user ? oidcIdTokenClaims(user, hasActiveWorkspaceMembership) : {}),
    }),
    // gfct --device: the person types the code shown in the terminal at /device.
    oauthDeviceAuthorization({ verificationUri: "/device" }),
    nextCookies(),
  ];
  if (process.env.BETTER_AUTH_API_KEY) list.unshift(dash({ apiKey: process.env.BETTER_AUTH_API_KEY }) as never);
  return list;
}

const announceAccount = (userId: string) => notifyPendingAccount(userId, `${appUrl()}/admin`);

function create() {
  return betterAuth({
    appName: APP_NAME,
    baseURL: appUrl(),
    basePath: "/api/auth",
    secret: process.env.BETTER_AUTH_SECRET,
    database: getPool(),
    trustedOrigins: [appUrl()],
    emailAndPassword: {
      enabled: true,
      minPasswordLength: 10,
      requireEmailVerification: true,
      // An unverified account may come from an invitation (lib/server/session.ts reserveAccount) or
      // from an earlier sign-up, by anyone. Signing up again answers like for any existing email.
      // Send the code the sign-up form then asks for, and drop every earlier way in (password, linked
      // GitHub account, session). The new password is not kept either: nobody has proved the email
      // yet, so none of these is the owner's for sure.
      async onExistingUserSignUp({ user }) {
        if (user.emailVerified) return;
        const { internalAdapter } = await auth().$context;
        await internalAdapter.deleteAccounts(user.id);
        await internalAdapter.deleteUserSessions(user.id);
        await auth().api.sendVerificationOTP({ body: { email: user.email, type: "email-verification" } });
      },
    },
    emailVerification: { autoSignInAfterVerification: true },
    // Social providers are registered only when their own client credentials are complete. GitHub
    // OAuth credentials are deliberately separate from the GitHub App credentials used for repos.
    socialProviders: socialProvidersConfig(),
    // Better Auth's GitHub adapter verifies the selected email by querying /user/emails, but its
    // trusted-provider bypass would allow an unverified GitHub email to link to an existing local
    // account. Keep GitHub out of trustedProviders so the verified-email guard remains active.
    account: { accountLinking: { enabled: true, trustedProviders: [...trustedAccountLinkingProviders] } },
    session: { expiresIn: 7 * 24 * 3600, updateAge: 24 * 3600 },
    // The JWT plugin's /token turns a browser session into a JWT; nothing here needs it.
    disabledPaths: ["/token"],
    rateLimit: { ...authRateLimit, customStorage: rateLimits().auth },
    advanced: {
      ipAddress: { ipAddressHeaders: [AUTH_IP_HEADER] },
      database: { generateId: ({ model }) => newId(model) },
      cookiePrefix: "gitfacet",
    },
    plugins: plugins(),
    // Accounts created with a verified email (email code, Google, GitHub). auth() watches the others.
    databaseHooks: {
      user: {
        create: {
          async after(user) {
            if (user.emailVerified) announceAccount(user.id);
          },
        },
      },
    },
    // A refused Google or GitHub sign-in comes back to the sign-in screen with ?error=<code>.
    onAPIError: { errorURL: `${appUrl()}/sign-in` },
  });
}

type Auth = ReturnType<typeof create>;
let instance: Auth | null = null;

/** The Better Auth instance (created on first use, so builds without DATABASE_URL still work). */
export function auth(): Auth {
  if (!instance) {
    instance = create();
    // Every request uses this one adapter, and awaits the same promise, so after this callback. When
    // it rejects, each request fails with that error: nothing to do here.
    instance.$context.then(({ internalAdapter }) => watchEmailVerification(internalAdapter, announceAccount), () => {});
  }
  return instance;
}
