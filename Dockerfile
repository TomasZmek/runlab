# Obraz runlab: jádro + moduly z Cargo workspace a webová aplikace (web/). Staví se z kořene repozitáře.

# Webová aplikace: statické soubory nezávislé na architektuře, staví se jednou na stroji buildu.
FROM --platform=$BUILDPLATFORM node:22-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web ./
RUN npm run check && npm run build

FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY modules ./modules
RUN cargo build --release -p runlab-app

FROM debian:bookworm-slim
LABEL org.opencontainers.image.source=https://github.com/TomasZmek/runlab \
      org.opencontainers.image.description="runlab: jádro a moduly"
# tesseract-ocr: import protokolu složení těla z obrázku (modul body, #112)
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tzdata tesseract-ocr && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/runlab /usr/local/bin/runlab
COPY --from=web /web/dist /usr/share/runlab/web
ENV RUNLAB_DATA=/data GARMIN_URL=http://garmin-connect:8000 BIND=0.0.0.0:8080 RUNLAB_WEB=/usr/share/runlab/web
EXPOSE 8080
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s CMD ["runlab", "healthcheck"]
CMD ["runlab"]
