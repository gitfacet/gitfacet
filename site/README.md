# site/ — landing publique GitFacet

Page de présentation publique de GitFacet, construite avec [Astro](https://astro.build)
en **site 100 % statique**. Elle s'articule autour d'un diagramme de Venn interactif
(`Git-based`, `Skills`, `With authorizations`) et d'un visualiseur « 1 dépôt → N facettes ».
Un seul petit script est livré au navigateur (les interactions du diagramme), dans un fichier
`/_astro/*.js` ; la page reste lisible en entier sans JavaScript.

Elle est indépendante de l'application web (`web/`, Next.js), servie ailleurs
(`https://app.gitfacet.com`). Les choix visuels sont décrits dans [`DESIGN.md`](DESIGN.md). The brand and design system (logo, colors, type, components, voice, tokens) are in [`brand/README.md`](brand/README.md) and on the `/brand` page.

## Prérequis

Node.js 22.23.4 ou plus récent (Node 24 recommandé, comme l'image Docker).

## Développement local

```sh
cd site
npm ci
npm run dev        # http://localhost:4321, rechargement automatique
```

## Construction statique

```sh
npm run check      # vérification des types et des composants Astro
npm run build      # produit le site dans dist/
npm run preview    # sert dist/ localement pour vérification
```

Vérification complète (celle à lancer avant un commit) :

```sh
bash site/scripts/ci.sh
```

## Deployment

The result is a plain `dist/` folder, served by **Cloudflare Pages** (project `gitfacet-site`,
declared in `infra/envs/site`) on `https://gitfacet.com`; `https://www.gitfacet.com` answers a
301 to it from the Cloudflare edge.

- `.github/workflows/cd-site.yml` rebuilds the site on every push to `main` that touches `site/`,
  uploads `dist/` with `wrangler pages deploy`, then runs `tests/e2e/smoke-site.sh`.
- `public/_headers` gives Cloudflare Pages the same security and cache headers as `nginx.conf`
  (strict content security policy, no framing, long immutable cache on `/_astro/`).
- `public/healthz` is the health check (`/healthz` answers `ok`).

`site/scripts/ci.sh` checks that both files land in `dist/`.

### Docker image (local tests and CI scans)

The Docker image is no longer deployed, but it is kept for local tests and for the Trivy scans
of `ci.yml`. It:

- builds the site with Node 24 Alpine (same pinned image as `web/Dockerfile`);
- serves it with unprivileged nginx (non-root user, UID 101) on port **8080**;
- runs on a read-only file system (only `/tmp` must be writable);
- adds the same security headers as `public/_headers` and a long cache on `/_astro/` (files
  with unique names).

Local test of the image, read-only and without capabilities:

```sh
docker build -t gitfacet-site site
docker run --rm --read-only --tmpfs /tmp --cap-drop=ALL \
  --security-opt=no-new-privileges:true -p 8080:8080 gitfacet-site
curl -i http://localhost:8080/healthz
```
