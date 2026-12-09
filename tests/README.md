# Tests

| Banc | Ce qu'il vérifie |
|---|---|
| [`phase0/`](phase0/README.md) | Les hypothèses josh dont dépend git-acl, sur un vrai `josh-proxy` : vues filtrées, push, coupure dans le temps, révocation, fuites possibles. |
| [`idp/`](idp/README.md) | La vérification des jetons d'identité (connexion Google) que la passerelle doit appliquer, face à un faux fournisseur d'identité. |
| [`e2e/`](e2e/README.md) | La passerelle Rust de `server/`, construite telle quelle, devant `josh-proxy` durci et un serveur Git amont : 13 scénarios (dont le dépôt réel `etdej/git-acl-demo`) et sous-commandes de harnais proxy local (`up`, `inspect`, `reset`, `proxy-test`, `self-test`, `down`) ; écarts avec la spécification du MVP consignés à part. |

```bash
tests/run.sh
```

Lance les trois bancs l'un après l'autre (environ cinq minutes, plus une minute la première
fois pour compiler la passerelle) et rend un code de sortie non nul si l'un échoue.
Prérequis : `bash`, `git`, `docker` (avec `docker compose`), `node` 22 ou plus, `npm`, `curl`
et `perl`. Tout ce que les bancs démarrent est détruit à la fin.

Détails, options et lancement d'un seul scénario : voir les README de chaque banc.
