# Naming & positionnement — GitFacet (`gitfacet.com`)

Décision arrêtée le **9 décembre 2026** pour le projet jusqu'ici nommé `git-acl`.

## Décision retenue

- **Nom produit :** **GitFacet** (nom de travail du dépôt conservé pour l'instant : `git-acl`).
- **Domaine principal :** `gitfacet.com` (vérifié disponible via WHOIS le 9 décembre 2026).
- **Handles / domaines connexes vérifiés libres le 9 décembre 2026 :** `gitfacet.io`, organisation/compte GitHub `github.com/gitfacet`.

## Justification & sens technique

- **Pattern *Facet* en sécurité par capacités (*Object-Capability Security*, Mark Miller / langage E) :** une *facette* est une projection restreinte d'un objet plus riche qui n'expose à un appelant que le sous-ensemble d'autorité autorisé. Cela décrit exactement la passerelle : un dépôt Git maître unique, projeté en vues filtrées et réversibles par humain ou agent IA.
- **Terrain libre :** aucune collision active sur le créneau Git / ACL / permissions (seule trace mineure : un ancien module Java `GitFacet` dans JBoss Forge).
- **Aucun jeu de mots gênant** en français ni en anglais.

## Points d'attention à compenser dans le messaging

1. **Premier réflexe « recherche à facettes » :** la majorité des développeurs associent spontanément *facet* aux filtres de recherche (Algolia, Elasticsearch) plutôt qu'au pattern de sécurité *Facet*. La tagline doit donc poser immédiatement le contrôle d'accès (ex. *« Per-folder access control for Git — every human and AI agent clones their own filtered facet of the repo »*).
2. **Test oral (*radio test*) :** en anglais, *Git Facet* peut se confondre à l'oral avec *Git Faucet* ; en français, veiller à l'orthographe sans `-te` (`GitFacet`, pas `GitFacette`).
3. **Préfixe `Git*` :** très clair pour la passerelle technique (développeurs et agents IA). À réévaluer pour la couche grand public si une interface « Notion dans Git » est exposée séparément à des équipes non techniques (RH, finance, ops).

## Collisions vérifiées (pistes écartées + veille)

Le préfixe `Git*` est très encombré sur ce créneau ; les noms ci-dessous ont été écartés après vérification le 9 décembre 2026 :

| Nom écarté | Raison / collision vérifiée |
|---|---|
| `GitScope` | Nom très clair sur le sens, mais pris partout : `gitscope.app` (plateforme active sécurité/conformité GitHub), `gitscope.com` (2017), `gitscope.io` (2016), `github.com/gitscope`, plus plusieurs CLI `git-scope`. |
| `GitFence` | `gitfence.dev` — contrôle d'accès par dossier/fichier et vues filtrées pour GitHub (prestataires / agents IA). **Concurrent direct à suivre.** |
| `GitSlice` | `gitslice.io` — tranches de dépôt filtrées par chemin pour agents IA. **Adjacent direct à suivre.** |
| `GitVeil` | Outil Rust de chiffrement transparent dans Git (compatible `git-crypt`). |
| `GitWard` | Outil CLI de chiffrement/sync de fichiers `.env` dans Git. |
| `Airlock` | `airlock.bot` — passerelle de sécurité / permissions pour agents IA devant Git et le filesystem. |

## Pistes alternatives restées propres (réserve)

En cas de besoin pour une sous-brique ou une interface non technique :
- **Filesystem filtré (`*FS`) :** `ScopeFS` (`scopefs.io` et `github.com/scopefs` libres ; `.com` pris), `VeilFS`, `PrismFS`, `FacetFS`, `BoundFS`, `PermFS`.
- **Arbre / Git :** `GitPrism` (`.io` libre ; `.com` et `gh/GitPRism` pris), `GitBound`, `GitChroot`, `TreeVeil`, `TreeSlice`, `FolioFS`, `GroveFS`.
- **Marque courte sans `Git*` :** `Lintel`, `Sluice`, `Rootward`, `Cloister`.

## Prochaines actions

- [ ] Acheter `gitfacet.com` (et éventuellement `gitfacet.dev` / `gitfacet.io` en protection).
- [ ] Réserver l'organisation GitHub `github.com/gitfacet`.
- [ ] Aligner le `README.md` (tagline + référence au pattern *Facet*) une fois le domaine acheté et la PR #2 fusionnée.
