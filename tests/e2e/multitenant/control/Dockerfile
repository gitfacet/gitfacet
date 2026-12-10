# Faux plan de contrôle du banc multi-locataire : Python de la même Alpine que l'amont.
ARG ALPINE_DIGEST
FROM alpine@${ALPINE_DIGEST}
RUN apk add --no-cache python3
COPY control.py /srv/control.py
EXPOSE 8080
CMD ["python3", "-I", "/srv/control.py"]
