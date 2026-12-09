# syntax=docker/dockerfile:1
# Image de production de web/ (plan de contrôle GitFacet). Contexte de construction : web/.
#   docker build -t gitfacet-web --build-arg NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY=pk_live_… web
# Démarrage : migrations Postgres (sauf GITFACET_MIGRATE_ON_START=0), puis server.js sur [::]:3000.

# node:24-alpine, épinglée par empreinte.
ARG NODE_IMAGE=node:24-alpine@sha256:0b019592717d952c939500c73f855a8441f7b6d0b9ad4b4cdcaf086c7de477c4

FROM ${NODE_IMAGE} AS deps
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci --no-audit --no-fund

FROM ${NODE_IMAGE} AS build
WORKDIR /app
ENV NEXT_TELEMETRY_DISABLED=1
# Figée dans le code envoyé au navigateur : c'est une clé publique, pas un secret.
ARG NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY=""
ENV NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY=${NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY}
COPY --from=deps /app/node_modules ./node_modules
COPY . .
# Les pages authentifiées sont rendues à la demande : la construction n'a besoin d'aucun secret.
RUN npm run build && rm -f .next/standalone/.env .next/standalone/.env.*

FROM ${NODE_IMAGE} AS runtime
WORKDIR /app
ENV NODE_ENV=production \
    NEXT_TELEMETRY_DISABLED=1 \
    HOSTNAME=:: \
    PORT=3000
COPY --from=build --chown=node:node /app/.next/standalone ./
COPY --from=build --chown=node:node /app/.next/static ./.next/static
COPY --from=build --chown=node:node /app/db ./db
# Le lanceur de migrations n'utilise que pg, déjà présent dans .next/standalone/node_modules (tracé par server.js).
USER node
EXPOSE 3000
CMD ["sh", "-c", "node db/migrate.mjs --on-start && exec node server.js"]
