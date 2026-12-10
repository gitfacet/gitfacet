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
});
