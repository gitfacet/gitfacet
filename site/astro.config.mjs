// @ts-check
import { defineConfig } from 'astro/config';

// Landing publique 100 % statique : aucun rendu serveur, aucun adaptateur.
export default defineConfig({
  site: 'https://gitfacet.com',
  output: 'static',
  trailingSlash: 'ignore',
  build: {
    // Toujours émettre les styles dans des fichiers /_astro/*.css :
    // la CSP du serveur (nginx.conf) interdit les styles et scripts en ligne.
    inlineStylesheets: 'never',
  },
  vite: {
    build: {
      // Ne jamais recopier un petit fichier dans le HTML ou le CSS : sans ce réglage, Astro
      // colle les scripts de moins de 4 Ko dans la page (bloqués par la CSP) et Vite encode
      // les petites polices en « data: » (interdit par font-src 'self').
      assetsInlineLimit: 0,
    },
  },
});
