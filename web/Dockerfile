# BuildKit is required for RUN --mount=type=cache (Docker 23+ default, or DOCKER_BUILDKIT=1).
# Production image for web/ (GitFacet control plane). Build context: web/.
#   docker build -t gitfacet-web web
# Startup: Postgres migrations (unless GITFACET_MIGRATE_ON_START=0), then server.js on [::]:3000.

# node:24-alpine, pinned by digest.
ARG NODE_IMAGE=node:24-alpine@sha256:0b019592717d952c939500c73f855a8441f7b6d0b9ad4b4cdcaf086c7de477c4

FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS deps
WORKDIR /app
COPY package.json package-lock.json ./
RUN --mount=type=cache,id=npm-web,target=/root/.npm npm ci --no-audit --no-fund

FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS build
ARG BUILDARCH TARGETARCH
WORKDIR /app
ENV NEXT_TELEMETRY_DISABLED=1
COPY --from=deps /app/node_modules ./node_modules
COPY . .
# Authenticated pages are rendered on demand: the build needs no secrets. public/ may have no file
# (git keeps no empty folder): create it so the runtime stage can always copy it.
RUN --mount=type=cache,id=next-web-cache,target=/app/.next/cache \
    --mount=type=cache,id=npm-web,target=/root/.npm \
    mkdir -p public && npm run build && rm -f .next/standalone/.env .next/standalone/.env.* \
 && if [ -n "${BUILDARCH:-}" ] && [ -n "${TARGETARCH:-}" ] && [ "$BUILDARCH" != "$TARGETARCH" ] && [ -d .next/standalone/node_modules/@img ]; then \
      case "$TARGETARCH" in \
        amd64) npm_cpu=x64 ;; \
        arm64) npm_cpu=arm64 ;; \
        *) echo "unsupported TARGETARCH: $TARGETARCH" >&2; exit 1 ;; \
      esac; \
      rm -rf .next/standalone/node_modules/@img/sharp-linuxmusl-* .next/standalone/node_modules/@img/sharp-libvips-linuxmusl-*; \
      NPM_CPU="$npm_cpu" node -e ' \
        const fs = require("fs"), path = require("path"), crypto = require("crypto"), { execFileSync } = require("child_process"); \
        const cpu = process.env.NPM_CPU, lock = JSON.parse(fs.readFileSync("package-lock.json", "utf8")).packages || {}; \
        const cacheDir = "/root/.npm/_sharp-cross", imgDir = ".next/standalone/node_modules/@img"; \
        fs.mkdirSync(cacheDir, { recursive: true }); \
        function verifySha512(buf, integrity, pkg) { \
          const m = /^sha512-(.+)$/.exec(String(integrity || "").trim()); \
          if (!m) throw new Error(`missing sha512 integrity for ${pkg}: ${integrity}`); \
          const expected = Buffer.from(m[1], "base64"), actual = crypto.createHash("sha512").update(buf).digest(); \
          if (actual.length !== expected.length || !crypto.timingSafeEqual(actual, expected)) throw new Error(`integrity mismatch for ${pkg}`); \
        } \
        (async () => { \
          for (const shortName of [`sharp-linuxmusl-${cpu}`, `sharp-libvips-linuxmusl-${cpu}`]) { \
            const lockKey = `node_modules/@img/${shortName}`, entry = lock[lockKey]; \
            if (!entry || !entry.resolved || !entry.integrity || !entry.version) throw new Error(`missing package-lock.json entry for ${lockKey}`); \
            const tgzPath = path.join(cacheDir, `${shortName}-${entry.version}.tgz`); \
            let buf = null; \
            if (fs.existsSync(tgzPath)) { \
              try { const cached = fs.readFileSync(tgzPath); verifySha512(cached, entry.integrity, lockKey); buf = cached; } \
              catch { fs.rmSync(tgzPath, { force: true }); } \
            } \
            if (!buf) { \
              const res = await fetch(entry.resolved); \
              if (!res.ok) throw new Error(`failed to fetch ${entry.resolved}: HTTP ${res.status}`); \
              buf = Buffer.from(await res.arrayBuffer()); \
              verifySha512(buf, entry.integrity, lockKey); \
              fs.writeFileSync(tgzPath, buf); \
            } \
            const extractDir = fs.mkdtempSync("/tmp/sharp-cross-"); \
            try { \
              execFileSync("tar", ["-xzf", tgzPath, "-C", extractDir]); \
              const pkgRoot = path.join(extractDir, "package"); \
              if (!fs.existsSync(pkgRoot)) throw new Error(`tarball missing package/ dir for ${lockKey}`); \
              const destDir = path.join(imgDir, shortName); \
              fs.rmSync(destDir, { recursive: true, force: true }); \
              fs.cpSync(pkgRoot, destDir, { recursive: true }); \
            } finally { fs.rmSync(extractDir, { recursive: true, force: true }); } \
          } \
        })().catch((err) => { console.error(err); process.exit(1); }); \
      '; \
    fi \
 && node -e ' \
      const fs = require("fs"), path = require("path"); \
      const target = process.env.TARGETARCH || (process.arch === "arm64" ? "arm64" : process.arch === "x64" ? "amd64" : ""); \
      const expected = { amd64: 0x003e, arm64: 0x00b7 }[target]; \
      if (!expected) { console.error(`unsupported target architecture for ELF check: ${target || process.arch}`); process.exit(1); } \
      function walk(dir) { \
        for (const ent of fs.readdirSync(dir, { withFileTypes: true })) { \
          const p = path.join(dir, ent.name); \
          if (ent.isDirectory()) { walk(p); continue; } \
          if (!ent.isFile()) continue; \
          const isNativeName = /\.(node|so(\..+)?)$/i.test(ent.name); \
          const hdr = Buffer.alloc(20), fd = fs.openSync(p, "r"); \
          let n = 0; \
          try { n = fs.readSync(fd, hdr, 0, 20, 0); } finally { fs.closeSync(fd); } \
          const isElf = n >= 4 && hdr[0] === 0x7f && hdr[1] === 0x45 && hdr[2] === 0x4c && hdr[3] === 0x46; \
          if (!isElf && !isNativeName) continue; \
          if (!isElf || n < 20 || hdr[5] !== 1) { console.error(`invalid ELF binary for ${target} in .next/standalone: ${p}`); process.exit(1); } \
          const machine = hdr.readUInt16LE(18); \
          if (machine !== expected) { console.error(`wrong-arch ELF binary in .next/standalone: ${p} (e_machine=0x${machine.toString(16)}, expected 0x${expected.toString(16)} for ${target})`); process.exit(1); } \
        } \
      } \
      walk(".next/standalone"); \
    '

FROM ${NODE_IMAGE} AS runtime
WORKDIR /app
ENV NODE_ENV=production \
    NEXT_TELEMETRY_DISABLED=1 \
    HOSTNAME=:: \
    PORT=3000
# Git comes before the build output, so a web change reuses this layer instead of downloading it
# again. The `--upgrade` after the copies still brings git and its dependencies to their latest
# versions at each build.
RUN apk add --no-cache git
COPY --from=build --chown=node:node /app/.next/standalone ./
COPY --from=build --chown=node:node /app/.next/static ./.next/static
# Standalone output leaves public/ out: without it, a file of public/ would fall through to the app.
COPY --from=build --chown=node:node /app/public ./public
COPY --from=build --chown=node:node /app/db ./db
# The migration runner only uses pg, already present in .next/standalone/node_modules (traced by server.js).
RUN apk add --no-cache --upgrade git
USER node
EXPOSE 3000
CMD ["sh", "-c", "node db/migrate.mjs --on-start && exec node server.js"]
