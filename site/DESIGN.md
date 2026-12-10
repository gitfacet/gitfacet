# Design de la landing GitFacet

Direction artistique : **« Facette / Prisme architectural »**. La page ressemble à une planche
d'architecte : papier froid (film de dessin), encre, grille de précision, trois pigments primaires. Elle raconte
une seule idée, portée par un diagramme de Venn interactif : GitFacet est l'intersection de
trois exigences que l'on n'obtient aujourd'hui que deux par deux.

## Principes

1. **Contenu d'abord** : tout le texte est dans le HTML rendu. La page reste lisible et complète
   sans JavaScript (les 7 zones du Venn sont alors toutes dépliées) et sans animation.
2. **Aucune valeur brute hors des jetons** : couleurs, tailles, espacements, polices, durées
   passent par les variables de `src/styles/tokens.css`. Seules exceptions : les cotes internes
   des SVG (unités du dessin) et les durées d'enchaînement des animations.
3. **Une seule source pour l'exemple** : `src/data/facets.ts` décrit les fichiers `.permissions`
   et calcule les rôles avec l'algorithme de la spécification. Le prisme du hero, le visualiseur,
   les fichiers affichés et le terminal en découlent : ils ne peuvent pas se contredire.
4. **Clair et sombre** : le thème suit la préférence du système (`prefers-color-scheme`). Le
   sombre ne redéfinit que des couleurs.
5. **Accessibilité** : contrastes AA au minimum (AAA pour le texte courant), focus visible,
   titres hiérarchisés, tout est utilisable au clavier, mouvement réduit respecté.

## Fichiers

| Fichier | Rôle |
| --- | --- |
| `src/styles/tokens.css` | Jetons de design (variables CSS). Seul fichier à changer pour un nouveau thème. Exported to `brand/tokens.json` by `npm run tokens`. |
| `src/styles/components.css` | Reusable components: role badges, status callouts, fields, cards, pigment dots. |
| `src/styles/brand.css` | Layout of the `/brand` page. |
| `src/pages/brand.astro` | Living brand and design system page (`/brand`). |
| `brand/` | Brand guide (`brand/README.md`), generated tokens, logo generator. |
| `public/brand/` | Logo, mark, app icon and social card (SVG). |
| `src/styles/fonts.css` | Déclaration des deux polices auto-hébergées. |
| `src/styles/global.css` | Base, mise en page, en-tête, hero, boutons, sections, pied de page. |
| `src/styles/venn.css` | Diagramme de Venn : états des zones, onglets, panneau, animation d'entrée. |
| `src/styles/facets.css` | Visualiseur « 1 dépôt → N facettes ». |
| `src/styles/prism.css` | Illustration du hero (faisceau → prisme → facettes). |
| `src/styles/code.css` | Cartes de code (`.permissions`, terminal). |
| `public/noscript.css` | Chargée seulement sans JavaScript : déplie les 7 panneaux du Venn. |
| `src/data/venn.ts` | Géométrie exacte des 7 zones et textes du diagramme. |
| `src/data/facets.ts` | Jeu d'exemple : fichiers `.permissions`, identités, arborescence, commits, calcul des rôles. |
| `src/components/Venn.astro` | SVG du Venn, onglets, panneaux et script d'interaction. |
| `src/components/FacetViewer.astro` | Visualiseur de facettes (sans script). |
| `src/components/HeroPrism.astro` | Illustration du hero, calculée à partir des mêmes droits. |
| `src/components/PermissionsExample.astro` | Fichiers `.permissions` générés et terminal `gfct`. |
| `src/components/BrandMark.astro` | Emblème : le cœur du Venn. |
| `src/layouts/Base.astro` | Squelette HTML (métadonnées, préchargement des polices, lien `noscript`). |
| `src/pages/index.astro` | Assemblage de la landing. |
| `public/favicon.svg` | Icône du site (même emblème). |

## Jetons

- **Papier et encre** : `--color-bg` (papier), `--color-surface` (papier clair), `--color-sunken`,
  `--color-text` (encre), `--color-muted`, `--color-line`, `--color-line-strong`, `--color-grid`
  (grille en filigrane), `--color-on-ink` (texte posé sur un aplat d'encre).
- **Trois pigments**, un par cercle du Venn, chacun en version « trait » et en version « texte »
  (plus sombre en thème clair, pour le contraste) : `--color-git` (vermillon), `--color-skills`
  (cobalt), `--color-auth` (ocre). Ils ne servent qu'à désigner ces trois notions ; les rôles
  `admin`, `write`, `read` se distinguent par le poids visuel (plein, contour, pointillé).
- **Code** : `--color-code-*`. Les blocs de code sont sombres dans les deux thèmes.
- **Typographie** : `--font-sans` (Archivo, police à largeur variable), `--font-mono`
  (JetBrains Mono), `--text-xs` à `--text-3xl`, `--leading-*`, `--weight-*`. La largeur des
  caractères se règle avec `--stretch-narrow` (étiquettes), `--stretch-normal` (texte) et
  `--stretch-wide` (titres) : c'est elle qui donne aux titres leur allure d'enseigne.
- **Espacements** : `--space-1` à `--space-24`.
- **Mise en page** : `--content-width`, `--gutter`, `--grid-cell` (pas de la grille), `--radius`
  (2 px : angles presque vifs), `--border-width`, `--border-strong`, `--offset-shadow` (ombre
  portée dure, décalée, sans flou).
- **Mouvement** : `--ease-out`, `--ease-in-out`, `--duration-fast`, `--duration`,
  `--duration-slow`, `--tour-step` (durée d'une étape de la visite guidée ; doit rester égale à
  `TOUR_STEP_MS` dans `Venn.astro`).

### Contrastes mesurés

Rapport de contraste WCAG du texte sur son fond, pris sur le moins favorable des deux fonds
(`--color-bg` et `--color-surface`). Seuils : 4,5 pour le niveau AA, 7 pour le niveau AAA.

| Couleur de texte | Clair | Sombre |
| --- | --- | --- |
| Texte courant (`--color-text`) | 16,3 | 15,4 |
| Texte secondaire (`--color-muted`) | 7,9 | 7,8 |
| Vermillon (`--color-git-text`) | 6,8 | 7,3 |
| Cobalt (`--color-skills-text`) | 9,2 | 9,3 |
| Ocre (`--color-auth-text`) | 6,9 | 9,5 |
| Texte sur encre (`--color-on-ink` sur `--color-text`) | 15,8 | 16,5 |
| Code : texte, commentaire, clé, chaîne (sur `--color-code-bg`) | 7,6 à 15,0 | 8,3 à 16,3 |

Les pigments « trait » (`--color-git`, `--color-skills`, `--color-auth`) ne colorent que des
traits et des aplats, jamais du texte ; ils dépassent 3:1 sur les deux fonds (3,6 au minimum).

## Polices

Archivo (titres et texte) et JetBrains Mono (code, étiquettes), toutes deux sous licence libre
SIL Open Font License 1.1. Elles viennent des paquets npm `@fontsource-variable/archivo` et
`@fontsource-variable/jetbrains-mono`, épinglés à une version exacte. `fonts.css` ne référence
que le jeu de caractères latin ; Vite copie les deux fichiers `.woff2` dans `/_astro/` avec un
nom à empreinte. Aucune requête ne part vers un autre domaine. Les dessins d'arborescence et les
flèches sont faits en CSS ou en SVG, pas avec des caractères spéciaux absents de ce jeu.

## Géométrie du Venn

Tout est calculé à la construction du site dans `src/data/venn.ts` ; le navigateur ne reçoit
que des tracés.

- **Cadre** : `viewBox` de 640 × 600. Trois cercles de rayon 190, dont les centres forment un
  triangle équilatéral de côté 210 autour du point (320, 330). `Git-based` en haut, `Skills` en
  bas à gauche, `With authorizations` en bas à droite.
- **7 zones exactes, sans recouvrement** : chaque zone est un tracé fermé fait d'arcs de cercle,
  construit à partir des six points où les cercles se croisent (pour chaque paire : un point
  « intérieur », situé dans le troisième cercle, et un point « extérieur »).
  - 3 zones « un seul cercle » : un grand arc extérieur et deux petits arcs.
  - 3 zones « deux cercles sur trois » : trois petits arcs.
  - 1 cœur : triangle aux côtés courbes entre les trois points intérieurs.
  Une zone = un élément cliquable. Aucun masque ni `clipPath` n'est nécessaire.
- **Rendu** : aplat teinté pour les cercles seuls ; hachures bicolores (les deux pigments
  concernés, orientées vers le centre) pour les intersections, qui sont des impasses ; encre
  pleine taillée en trois facettes pour le cœur `GitFacet`.
- **Libellés** : placés par angle et distance depuis le centre. Sur petit écran, les libellés
  longs des intersections laissent la place à leur numéro (04, 05, 06) ; le libellé complet
  reste dans les onglets et le panneau. Les repères (numéro, référence) grossissent en deux
  paliers (40rem puis 26rem) pour rester au-dessus de 8,5 px à l'écran jusqu'à 320 px de large.
- **Emblème** : `BrandMark.astro` et `favicon.svg` reprennent le tracé du cœur.

## États et interactions du Venn

- **Zone affichée** : classe `is-active` sur la zone, son contour, son libellé, son onglet et
  son panneau. Les autres zones sont mises en sourdine.
- **Cercles** : classe `is-on` sur les cercles qui couvrent la zone affichée (trait plein et
  épais) ; les autres passent en pointillé. On voit ainsi ce qui manque.
- **Souris** : le survol d'une zone l'affiche provisoirement, le clic la sélectionne.
- **Clavier** : les 7 onglets forment une liste d'onglets (`tablist`) : `Tab` pour y entrer,
  flèches, `Début`, `Fin` pour changer de zone, `Entrée` ou `Espace` pour sélectionner. Le
  panneau est un `tabpanel` relié à son onglet.
- **Visite guidée** : boutons précédent / suivant, et un bouton à bascule (`aria-pressed`) qui
  parcourt les zones de 01 à 07, une toutes les `--tour-step`. Toute action l'arrête.
- **Sans JavaScript** : les onglets sont de simples liens d'ancre et `noscript.css` affiche les
  7 panneaux à la suite.

## Visualiseur de facettes

Quatre boutons radio (`@direction`, `@finance`, `@produit`, `compta-bot`) et le sélecteur CSS
`:has()` : aucune ligne de script. Chaque ligne porte les classes `hide-<identité>` des
identités qui ne la voient pas ; quand le bouton correspondant est coché, la ligne se replie
dans la colonne « facette » et se barre dans la colonne « dépôt complet ». Un tableau de synthèse
reprend tous les rôles ; il sert aussi de repli pour un navigateur sans `:has()`.

## Animations

| Séquence | Déroulé | Déclenchement |
| --- | --- | --- |
| Prisme du hero | le faisceau se trace, le prisme apparaît, les 4 facettes partent l'une après l'autre | au chargement |
| Entrée du Venn | 1. les cercles convergent en se traçant ; 2. les zones se remplissent de l'extérieur vers l'intérieur ; 3. le cœur `GitFacet` s'allume en pivotant et ses arêtes se tracent | quand le schéma arrive à l'écran |
| Changement de zone | fondu des aplats, contour de la zone, montée en cascade du panneau | sélection ou survol |
| Visite guidée | barre de progression sous l'onglet en cours | bouton « Visite guidée » |
| Changement d'identité | les lignes interdites se replient, les rôles glissent en place | bouton radio |

Règles :

- Les animations d'entrée n'ont pas d'état caché permanent : si le script ne s'exécute pas, elles
  se jouent au chargement et la page finit dans son état normal.
- `@media (prefers-reduced-motion: reduce)` supprime toutes les animations et transitions : la
  page s'affiche directement dans son état final, et la visite guidée change de zone sans effet.

## Contraintes à respecter pour toute évolution

- **Politique de sécurité du contenu (CSP)** : `nginx.conf` interdit les scripts et les styles
  écrits directement dans le HTML, et toute ressource d'un autre domaine.
  - Styles : dans un fichier `.css` ou un bloc `<style>` de composant. Jamais d'attribut
    `style="..."`, jamais de `element.style` dans un script : les états passent par des classes
    et des attributs `data-*` / `aria-*`.
  - Scripts : uniquement des balises `<script>` ordinaires dans un composant `.astro`. Pas de
    `is:inline`. `astro.config.mjs` fixe `vite.build.assetsInlineLimit: 0`, sans quoi Astro
    recopierait les petits scripts dans la page.
  - Polices et images : servies par le site lui-même.
- `scripts/ci.sh` refuse un `index.html` qui contient du style ou du script en ligne.
- **Exemples `.permissions`** : granularité dossier (ADR-001). Seules les clés `version: 2`,
  `inherit` et `grants` existent ; pas de `files:`, `push_mode`, `history_on_grant`, ni de
  principal commençant par `agent-`. `src/data/facets.ts` fait échouer la construction du site
  si un exemple sort de ce format.
