## Context

Plan : `docs/design/saas-multitenant-blueprint.md` §3 ; lot B de `docs/design/opus-work-packages.md` §4. Ce document ne reprend que les choix faits pendant la mise en œuvre et les écarts au plan.

## Decisions

1. **Rotation des ports.** Le plan (§3.2) attache un port fixe à chaque emplacement (`base + i`). josh-proxy écoute sans réutilisation d'adresse (`SO_REUSEADDR`) : après l'arrêt d'un josh, son port reste inutilisable environ une minute (connexions en attente de fermeture, état TIME_WAIT). Avec un seul emplacement, la reprise de l'emplacement trouvait donc le port occupé et rendait `Busy` pendant une minute. Chaque lancement prend désormais le port libre suivant d'une plage de 64 ports à partir de `JOSH_POOL_BASE_PORT`, en tournant ; l'`ALERTE` « port occupé » n'est écrite que si toute la plage est prise.
2. **`--require-auth` ajouté à la commande de josh.** Sans lui, josh-proxy accepte une requête sans identifiants et la passe à l'amont avec les siens : la passerelle envoie toujours le jeton de l'espace de travail, mais un service voisin du réseau privé (risque O4) ne doit pas pouvoir lire le cache sans jeton.
3. **Six réglages Git au lieu de trois.** L'environnement de chaque josh porte les trois réglages `uploadpack.*` du plan, plus `http.followRedirects=false`, `protocol.file.allow=never` et `protocol.ext.allow=never` : le même jeu que `dist/entrypoint.sh` depuis le lot A.
4. **Intervalle de la tâche d'inactivité.** 30 s comme au plan, mais au plus la moitié de `JOSH_POOL_IDLE_SECS` (1 s au moins) : avec `JOSH_POOL_IDLE_SECS=3` (scénario M07), un passage toutes les 30 s ne tiendrait pas l'attente de 6 s.
5. **Entretien déclenché par la garde.** `maintenance.maintain` n'est pas appelé par le bail lui-même : la destruction de la garde rendue par `PackMaintenance::enter` le déclenche déjà (lot A). Le bail ajoute seulement la mise à jour de `.gitfacet-last-used`.
6. **Outil d'abandon des droits (V4).** L'image `joshproject/josh-proxy:r26.08.28` (Alpine 3.22) n'a que le `setpriv` de busybox, qui ne change pas d'utilisateur. L'image SaaS installe `su-exec` (paquet Alpine).
7. **`tini` en UID 2001.** La passerelle, processus n° 1, ne ramasse pas les processus `git` orphelins laissés par un josh arrêté : ils restaient zombies (vu au banc). `entrypoint.sh` se remplace par `su-exec 2001:2001 tini -g -- gitfacet-saas` : `tini` est le processus n° 1, déjà sans droits, et aucun processus ne reste en root.
8. **Préparation du volume.** `entrypoint.sh` ne reprend la racine du volume que si elle n'appartient pas déjà à git, et fait `chmod` avant `chown` : l'image démarre avec `--cap-drop=ALL` plus `CHOWN`, `SETUID` et `SETGID` seulement. `/cache` appartient à root (0755), `/cache/josh` à git (0700).
9. **Personnes du banc.** `tenant-saas` n'accepte que des sujets `^user_[A-Za-z0-9]+$` (identifiants Clerk). En `identity-dev`, le sujet est le nom d'utilisateur Basic : le banc emploie `user_alice` et `user_bob` au lieu de `alice` et `bob`.
10. **Délai réseau.** `GITFACET_CONTROL_TIMEOUT_MS` est borné de 1 à 60 000 ms ; le plan ne donnait que le défaut.

## Risks / Trade-offs

- **Ports de josh joignables par le réseau privé** (O4) : josh-proxy écoute sur toutes les interfaces du conteneur. `--require-auth` (décision 2) réduit l'exposition sans la supprimer : un service voisin qui détiendrait un jeton GitHub valide pourrait passer par josh.
- **Miroir de josh non regroupé** : comme pour l'image OSS, seule la copie de travail (`overlay`) de chaque cache est entretenue.
- **Une seule instance** : le volume Railway ne se partage pas ; un redémarrage interrompt les opérations en cours.
- **Délai de révocation** : un retrait de membre prend effet en `GITFACET_MEMBERSHIP_TTL_SECS` au plus (60 s par défaut).
