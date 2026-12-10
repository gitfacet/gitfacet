# Design de la landing GitFacet

Le rendu actuel est volontairement **basique, typographique et sobre**. Il sert de socle
propre à un futur travail esthétique (par exemple un skill de design dédié), qui pourra
changer l'apparence sans toucher à la structure ni au déploiement.

## Principes

1. **Contenu d'abord** : une page lisible sans aucun style doit déjà raconter le produit.
2. **Zéro JavaScript côté navigateur** par défaut. Astro ne livre que du HTML et du CSS.
3. **Aucune valeur brute hors des jetons** : couleurs, tailles, espacements, polices et
   rayons passent tous par les variables de `src/styles/tokens.css`.
4. **Clair et sombre** : le thème suit la préférence du système
   (`prefers-color-scheme`). Le sombre ne redéfinit que des couleurs.
5. **Accessibilité** : contrastes suffisants, focus visible, titres hiérarchisés,
   navigation au clavier.

## Fichiers

| Fichier | Rôle |
| --- | --- |
| `src/styles/tokens.css` | Jetons de design (variables CSS). Seul fichier à changer pour un nouveau thème. |
| `src/styles/global.css` | Styles de base et classes de mise en page, uniquement à partir des jetons. |
| `src/layouts/Base.astro` | Squelette HTML commun (métadonnées, favicon, feuille de style). |
| `src/pages/index.astro` | Contenu de la landing (hero, piliers, exemple, pied de page). |
| `public/favicon.svg` | Icône du site. |

## Familles de jetons

- `--color-*` : fond, surface, texte, texte secondaire, bordure, accent, blocs de code.
- `--font-*`, `--text-*`, `--leading-*`, `--weight-*` : typographie.
- `--space-1` à `--space-16` : échelle d'espacement (multiples de 0,25 rem).
- `--content-width`, `--gutter`, `--radius`, `--border-width` : mise en page.

## Contraintes à respecter pour toute évolution

- **Politique de sécurité du contenu (CSP)** : `nginx.conf` interdit les scripts et les
  styles écrits directement dans le HTML. Tout style va dans un fichier `.css` ou un bloc
  `<style>` d'un composant Astro (compilé en fichier), tout script dans un fichier
  `<script>` traité par Astro. Pas d'attribut `style="..."`.
- **Polices externes** : la CSP n'autorise que le même domaine. Une police web doit être
  auto-hébergée dans `public/` (ou la CSP de `nginx.conf` adaptée en conséquence).
- `scripts/ci.sh` refuse un `index.html` qui contient du style ou du script en ligne.

## Pistes pour le futur skill de design

- Palette de marque et typographie dédiée (police auto-hébergée).
- Illustrations ou schéma du filtrage « un dépôt → plusieurs facettes ».
- Composants Astro réutilisables (`src/components/`) : bouton, carte, bloc de code.
- Bascule manuelle clair/sombre (nécessitera un petit script, à placer dans un fichier).
