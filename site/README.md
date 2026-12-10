# site/ — landing publique GitFacet

Page de présentation publique de GitFacet, construite avec [Astro](https://astro.build)
en **site 100 % statique**. Elle s'articule autour d'un diagramme de Venn interactif
(`Git-based`, `Skills`, `With authorizations`) et d'un visualiseur « 1 dépôt → N facettes ».
Un seul petit script est livré au navigateur (les interactions du diagramme), dans un fichier
`/_astro/*.js` ; la page reste lisible en entier sans JavaScript.

Elle est indépendante de l'application web (`web/`, Next.js), servie ailleurs
(`https://app.gitfacet.com`). Les choix visuels sont décrits dans [`DESIGN.md`](DESIGN.md).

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

## Déploiement

Le résultat est un simple dossier `dist/` : n'importe quel hébergeur statique convient.

### Railway (image Docker)

Créer un service dont le dossier racine est `site/`. Railway lit `railway.toml`,
construit `Dockerfile` et vérifie la santé du service sur `/healthz`.

L'image :

- construit le site avec Node 24 Alpine (même image épinglée que `web/Dockerfile`) ;
- le sert avec nginx sans privilèges (utilisateur non-root, UID 101) sur le port **8080** ;
- fonctionne en système de fichiers en lecture seule (seul `/tmp` doit être inscriptible) ;
- ajoute les en-têtes de sécurité (politique de sécurité du contenu stricte, interdiction
  d'affichage dans un cadre, etc.) et un cache long sur `/_astro/` (fichiers à nom unique).

Test local de l'image, avec les mêmes restrictions qu'en production :

```sh
docker build -t gitfacet-site site
docker run --rm --read-only --tmpfs /tmp --cap-drop=ALL \
  --security-opt=no-new-privileges:true -p 8080:8080 gitfacet-site
curl -i http://localhost:8080/healthz
```

### Cloudflare Pages (ou équivalent)

- Dossier racine : `site`
- Commande de build : `npm run build`
- Dossier publié : `dist`

Penser à reproduire les en-têtes de sécurité de `nginx.conf` (fichier `public/_headers`
pour Cloudflare Pages) si ce mode est retenu.
