# BuildKit is required for RUN --mount=type=cache (Docker 23+ default, or DOCKER_BUILDKIT=1).
# Production image for web/ (GitFacet control plane). Build context: web/.
#   docker build -t gitfacet-web web
# Startup: Postgres migrations (unless GITFACET_MIGRATE_ON_START=0), then server.js on [::]:3000.

# node:24-alpine, pinned by digest.
ARG NODE_IMAGE=node:24-alpine@sha256:0b019592717d952c939500c73f855a8441f7b6d0b9ad4b4cdcaf086c7de477c4

FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS deps
WORKDIR /app
COPY package.json package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund

FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS build
WORKDIR /app
ENV NEXT_TELEMETRY_DISABLED=1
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
