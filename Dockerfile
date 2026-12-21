# Obraz runlab: jádro + moduly z Cargo workspace. Staví se z kořene repozitáře.
FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY modules ./modules
RUN cargo build --release -p runlab-app

FROM debian:bookworm-slim
LABEL org.opencontainers.image.source=https://github.com/TomasZmek/runlab \
      org.opencontainers.image.description="runlab: jádro a moduly"
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tzdata && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/runlab /usr/local/bin/runlab
ENV RUNLAB_DATA=/data GARMIN_URL=http://garmin-connect:8000 BIND=0.0.0.0:8080
EXPOSE 8080
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s CMD ["runlab", "healthcheck"]
CMD ["runlab"]
