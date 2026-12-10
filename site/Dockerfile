# syntax=docker/dockerfile:1
# Image de production de la landing publique GitFacet (site/, Astro statique).
# Contexte de construction : site/.
#   docker build -t gitfacet-site site
#   docker run --read-only --tmpfs /tmp --cap-drop=ALL -p 8080:8080 gitfacet-site
# Sert dist/ via nginx non-root sur le port 8080 ; GET /healthz répond 200.

# --- Construction : même image Node 24 Alpine épinglée que web/Dockerfile ---
FROM node:24-alpine@sha256:0b019592717d952c939500c73f855a8441f7b6d0b9ad4b4cdcaf086c7de477c4 AS build
WORKDIR /app
ENV ASTRO_TELEMETRY_DISABLED=1
COPY package.json package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY . .
RUN npm run build

# --- Exécution : nginx non-root (nginxinc/nginx-unprivileged:1.29-alpine) ---
FROM nginxinc/nginx-unprivileged:1.29-alpine@sha256:0c79d56aee561a1d81c63f00eee5fb5fe29279560cdc55e91425133104c7fbe6 AS runtime
USER root
RUN apk upgrade --no-cache
COPY --chown=root:root --chmod=0644 nginx.conf /etc/nginx/nginx.conf
COPY --from=build --chown=root:root /app/dist /usr/share/nginx/html
# Utilisateur nginx de l'image de base (UID 101), jamais root.
USER 101:101
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
  CMD wget -q -O /dev/null http://127.0.0.1:8080/healthz || exit 1
CMD ["nginx", "-g", "daemon off;"]
