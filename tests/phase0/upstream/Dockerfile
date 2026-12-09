# Serveur Git « amont » minimal : git http-backend (CGI) servi par lighttpd.
#   /git/<repo>.git      dépôts ouverts (lecture et push sans mot de passe)
#   /private/<repo>.git  dépôts protégés par mot de passe (compte de service svc)
ARG ALPINE_DIGEST
FROM alpine@${ALPINE_DIGEST}
ARG APK_GIT
ARG APK_LIGHTTPD
RUN apk add --no-cache "git=${APK_GIT}" "git-daemon=${APK_GIT}" "lighttpd=${APK_LIGHTTPD}" "lighttpd-mod_auth=${APK_LIGHTTPD}" \
 && mkdir -p /srv/git /srv/private /srv/www && chown -R lighttpd:lighttpd /srv \
 && git config --system init.defaultBranch main \
 && git config --system http.receivepack true \
 && git config --system safe.directory '*'
COPY lighttpd.conf /etc/lighttpd/lighttpd.conf
COPY users /etc/lighttpd/users
COPY new-repo /usr/local/bin/new-repo
RUN chmod 0755 /usr/local/bin/new-repo
EXPOSE 80
CMD ["lighttpd", "-D", "-f", "/etc/lighttpd/lighttpd.conf"]
