// @ts-check
import { defineConfig } from 'astro/config';

// 100% static public landing page: no server rendering, no adapter.
export default defineConfig({
  site: 'https://gitfacet.com',
  output: 'static',
  trailingSlash: 'ignore',
  build: {
    // Always emit styles into /_astro/*.css files:
    // the server CSP (nginx.conf) forbids inline styles and scripts.
    inlineStylesheets: 'never',
  },
  vite: {
    build: {
      // Never inline small assets into HTML or CSS: without this setting, Astro inlines
      // scripts under 4 KB into the page (blocked by CSP) and Vite encodes small fonts
      // as `data:` URIs (forbidden by `font-src 'self'`).
      assetsInlineLimit: 0,
    },
  },
});
