# Simulation du fournisseur d'identité

Fait passer des jetons d'identité (ID tokens OpenID Connect, au format JWT signé) par le
**même contrôle qu'en production** : découverte de la configuration du fournisseur,
récupération de ses clés publiques, puis vérification de la signature, de l'émetteur,
du destinataire, des dates, du domaine Google Workspace (`hd`) et de l'email vérifié.
Seule l'adresse du fournisseur change ; il n'y a aucun mode test dans le vérificateur.

Ce banc est celui du fournisseur d'identité `oidc` de la passerelle. Depuis l'échange
d'architecture du 9/12/2026, l'identité est une brique interchangeable et le produit a
aussi un fournisseur `dev` (le mot de passe est pris pour l'identifiant), jamais actif par
défaut : la règle « aucun mode test dans le produit » est amendée par la décision D32 de
`openspec/changes/mvp-phase-1/design.md`. Elle reste vraie pour le vérificateur `oidc`.
Le client OAuth `gitacl-cli` des cas 2 et 26 est une application déclarée chez le
fournisseur d'identité, pas la CLI de git-acl.

## Prérequis

Docker (arm64 ou amd64), Node 22 ou plus et npm, `openssl`, `git`, `curl`. Rien n'est
installé globalement : la seule dépendance (`jose`) va dans `tests/idp/node_modules`.

## Commande

```bash
tests/idp/run.sh
```

Code de sortie 0 si les 29 cas donnent le résultat attendu, 1 sinon, 2 si l'environnement
manque. Le script crée un certificat de test, démarre le faux fournisseur (projet compose
`gitacl-idp`, port hôte aléatoire, `GITACL_IDP_PORT` pour le fixer), lance les cas, puis
supprime conteneur, réseau et fichiers temporaires (`.work/`), même en cas d'échec.

## Composants

| Fichier | Rôle |
|---|---|
| `compose.yaml` | Faux fournisseur `ghcr.io/navikt/mock-oauth2-server:7.0.1@sha256:eb07a0a6…3390`, servi en HTTPS |
| `verifier.mjs` | Vérificateur de référence : les contrôles que la passerelle doit appliquer |
| `handmade-idp.mjs` | Fournisseur fait main (clés générées par le test) pour la rotation de clés |
| `gateway-stub.mjs` | Ébauche de passerelle : jeton en mot de passe HTTP, puis `git http-backend` |
| `cases.mjs` | Les cas et le tableau final |

Dépendance épinglée : `jose` 6.2.18 (`package-lock.json`, installée par `npm ci`).

## Cas couverts

| # | Cas | Attendu |
|---|---|---|
| 1 | Identité valide, connexion navigateur complète (code d'autorisation + PKCE) | acceptée, `alice` |
| 2 | Deuxième identité, client OAuth de la ligne de commande | acceptée, `bob` |
| 3 | Domaine `hd` étranger | refusée |
| 4 | `hd` absent (compte Gmail personnel) | refusée |
| 5 | Email non vérifié | refusée |
| 6 | Email absent | refusée |
| 7 | Email d'un domaine secondaire malgré un `hd` correct | refusée |
| 8 | Jeton expiré | refusée |
| 9 | Durée de vie supérieure à une heure | refusée |
| 10 | Émis dans le futur | refusée |
| 11 | Destinataire `aud` étranger | refusée |
| 12 | Plusieurs destinataires | refusée |
| 13 | Émetteur `iss` étranger | refusée |
| 14 | `nonce` d'une autre session navigateur | refusée |
| 15 | Compte de service absent de la liste | refusée |
| 16 | Signé par une clé inconnue | refusée |
| 17 | Sans signature (`alg: none`) | refusée |
| 18 | Signé en HMAC avec la clé publique comme secret | refusée |
| 19 | Contenu modifié après signature | refusée |
| 20 | Compte de service listé (agent sans navigateur) | acceptée, `agent-ci` |
| 21-22 | Avant puis après rotation des clés du fournisseur | acceptées |
| 23 | Identifiant de clé connu, mais autre clé | refusée |
| 24 | Document de découverte annonçant un autre émetteur | refus au démarrage |
| 25 | Émetteur en `http` | refus au démarrage |
| 26-27 | `git clone` réel avec le jeton (humain, puis agent) en mot de passe | réussi |
| 28-29 | `git clone` avec jeton expiré, puis sans jeton | échoue |
