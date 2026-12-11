# syntax=docker/dockerfile:1
# Production image for web/ (GitFacet control plane). Build context: web/.
#   docker build -t gitfacet-web --build-arg NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY=pk_live_... web
# Startup: Postgres migrations (unless GITFACET_MIGRATE_ON_START=0), then server.js on [::]:3000.

# node:24-alpine, pinned by digest.
ARG NODE_IMAGE=node:24-alpine@sha256:0b019592717d952c939500c73f855a8441f7b6d0b9ad4b4cdcaf086c7de477c4

FROM ${NODE_IMAGE} AS deps
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci --no-audit --no-fund

FROM ${NODE_IMAGE} AS build
WORKDIR /app
ENV NEXT_TELEMETRY_DISABLED=1
# Baked into the client bundle: this is a publishable key, not a secret.
ARG NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY=""
ENV NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY=${NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY}
COPY --from=deps /app/node_modules ./node_modules
COPY . .
# Authenticated pages are rendered on demand: the build needs no secrets. public/ may have no file
# (git keeps no empty folder): create it so the runtime stage can always copy it.
RUN mkdir -p public && npm run build && rm -f .next/standalone/.env .next/standalone/.env.*

FROM ${NODE_IMAGE} AS runtime
WORKDIR /app
ENV NODE_ENV=production \
    NEXT_TELEMETRY_DISABLED=1 \
    HOSTNAME=:: \
    PORT=3000
COPY --from=build --chown=node:node /app/.next/standalone ./
COPY --from=build --chown=node:node /app/.next/static ./.next/static
# Standalone output leaves public/ out: without it, a file of public/ would fall through to the app.
COPY --from=build --chown=node:node /app/public ./public
COPY --from=build --chown=node:node /app/db ./db
# The migration runner only uses pg, already present in .next/standalone/node_modules (traced by server.js).
USER node
EXPOSE 3000
CMD ["sh", "-c", "node db/migrate.mjs --on-start && exec node server.js"]
