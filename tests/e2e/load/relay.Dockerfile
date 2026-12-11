# Instrumented relay (relay.py) for the load and robustness suite: Python on the same pinned
# Alpine as the harness upstream server (tests/phase0/versions.env, load/versions.env).
ARG ALPINE_DIGEST
FROM alpine@${ALPINE_DIGEST}
ARG APK_PYTHON3
RUN apk add --no-cache "python3=${APK_PYTHON3}"
COPY relay.py /usr/local/bin/relay.py
USER nobody
EXPOSE 8080
ENTRYPOINT ["python3", "-u", "/usr/local/bin/relay.py"]
