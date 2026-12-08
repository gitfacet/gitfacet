# Tests

| Banc | Ce qu'il vérifie |
|---|---|
| [`phase0/`](phase0/README.md) | Les hypothèses josh dont dépend git-acl, sur un vrai `josh-proxy` : vues filtrées, push, coupure dans le temps, révocation, fuites possibles. |
| [`idp/`](idp/README.md) | La vérification des jetons d'identité (connexion Google) que la passerelle doit appliquer, face à un faux fournisseur d'identité. |

```bash
tests/run.sh
```

Lance les deux bancs l'un après l'autre (environ une minute) et rend un code de sortie non
nul si l'un échoue. Prérequis : `bash`, `git`, `docker` (avec `docker compose`), `node` 22
ou plus et `npm`. Tout ce que les bancs démarrent est détruit à la fin.

Détails, options et lancement d'un seul scénario : voir les README de chaque banc.
