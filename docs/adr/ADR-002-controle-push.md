# ADR-002 — Contrôle du push : refus sans fuite, priorité des codes, sous-dossier caché préservé

**Statut :** acceptée, 9 décembre 2026. Le push n'est pas encore construit : aujourd'hui, tout `git push` répond 403.

## Contexte

Un push arrive par une vue filtrée : la personne ne voit pas les dossiers cachés, mais son commit doit être rejoué dans l'amont complet. Deux risques :

1. Révéler, par un message de refus, l'existence d'un chemin caché.
2. Effacer, par un `git rm -r` d'un dossier visible, un sous-dossier caché que la personne ne voyait pas (scénario S07).

## Décision

1. **Format unique des refus.** Une ligne par motif (au plus 20, puis `… et N autres`) :
   `remote: git-acl: refusé : <chemin> : <code> : <explication>`.
   Le chemin cité est toujours un chemin que la personne voit ou vient de pousser, jamais un chemin caché.
2. **Priorité stricte entre les trois codes principaux.** Pour un même chemin, seul le premier motif qui s'applique est rendu :
   1. `non-autorise` : la personne n'a pas le droit d'écrire à cet endroit. Explication toujours identique (`écriture non autorisée sur ce chemin`), que le chemin existe ou non, qu'il soit caché ou seulement en lecture ;
   2. `format` : fichier de droits invalide ou nom réservé (`files:`, `push_mode`, `history_on_grant`, `owners`, `.org/groups/all.yaml`, `.org/agents.yaml`) ;
   3. `lecteurs-differents` : un même commit touche des dossiers qui n'ont pas les mêmes lecteurs ; il faut le séparer, sinon son message serait montré à des personnes qui ne voient qu'une partie du changement. Ce contrôle n'a lieu que si le push n'a aucun refus `non-autorise`.
   Les autres codes (`branche`, `avance-rapide`, `fusion`, `fichier-trop-gros`, `push-trop-gros`, `amont`) portent sur le push entier, pas sur un chemin.
3. **Tout ou rien.** Un seul refus rejette tout le push ; l'amont reste strictement inchangé.
4. **Sous-dossier caché préservé (S07, option A).** `git rm -r <dossier visible>` est accepté si la personne a le droit d'écrire dans ce dossier : le contenu visible est supprimé et tout sous-dossier caché est gardé tel quel dans l'amont (même identifiant d'arbre).
5. **Historique linéaire, une seule branche.** Seul `main` est accepté ; pas de commit de fusion.

## Conséquences

- Limite assumée : une personne qui peut écrire dans un dossier peut deviner si un nom caché y existe (pousser à un nom libre est accepté, à un nom caché refusé). C'est inhérent au contrôle des écritures et documenté dans la spécification.
- Le rejeu du push dans l'amont passe par josh (opération inverse du filtre), vérifiée en Phase 0 ([`tests/phase0/`](../../tests/phase0/README.md)).
- Le banc E2E vérifie chaque refus des deux côtés (client et amont) : [`banc-e2e`](../../openspec/specs/banc-e2e/spec.md).
- Spécification : [`controle-push`](../../openspec/specs/controle-push/spec.md).

## Alternatives écartées

- **Refuser S07** (interdire la suppression d'un dossier qui contient un sous-dossier caché) : le refus révélerait l'existence du sous-dossier.
- **Supprimer aussi le sous-dossier caché** : perte de données que la personne ne pouvait pas voir.
- **Messages de refus détaillés** (citer le dossier caché ou le groupe manquant) : fuite d'information.
