ARG ALPINE_DIGEST
FROM alpine@${ALPINE_DIGEST}
ARG APK_GIT
ARG APK_LIGHTTPD
RUN apk add --no-cache "git=${APK_GIT}" "git-daemon=${APK_GIT}" "lighttpd=${APK_LIGHTTPD}" "lighttpd-mod_auth=${APK_LIGHTTPD}" ca-certificates \
 && mkdir -p /srv/private /srv/www && chown -R lighttpd:lighttpd /srv \
 && git config --system init.defaultBranch main && git config --system http.receivepack true && git config --system safe.directory '*'
COPY lighttpd.conf /etc/lighttpd/lighttpd.conf
COPY users /etc/lighttpd/users
COPY seed-repo /usr/local/bin/seed-repo
RUN chmod 755 /usr/local/bin/seed-repo
EXPOSE 80
CMD ["lighttpd", "-D", "-f", "/etc/lighttpd/lighttpd.conf"]
