# Minimal upstream Git server: git http-backend (CGI) served by lighttpd.
#   /git/<repo>.git      open repos (read and push without password)
#   /private/<repo>.git  password-protected repos (service account svc)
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
