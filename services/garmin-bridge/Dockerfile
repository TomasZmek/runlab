FROM python:3.12-slim-bookworm
LABEL org.opencontainers.image.source=https://github.com/TomasZmek/runlab \
      org.opencontainers.image.description="runlab: Garmin most (garmin-connect)"
# Stejne cesty jako puvodni kontejner garmin-connect (/runtime/venv, /app), aby sedely navody v n8n.
RUN apt-get update && apt-get install -y --no-install-recommends tzdata && rm -rf /var/lib/apt/lists/*
RUN python -m venv /runtime/venv \
 && /runtime/venv/bin/pip install --no-cache-dir "garminconnect==0.3.22"
WORKDIR /app
COPY server.py login.py ./
ENV GARMINTOKENS=/data/tokens PYTHONUNBUFFERED=1
EXPOSE 8000
HEALTHCHECK --interval=60s --timeout=5s CMD /runtime/venv/bin/python -c "import urllib.request;urllib.request.urlopen('http://127.0.0.1:8000/health',timeout=4)"
CMD ["/runtime/venv/bin/python", "/app/server.py"]
