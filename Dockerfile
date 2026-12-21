# Obraz runlab: jádro + moduly z Cargo workspace. Staví se z kořene repozitáře.
FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY modules ./modules
RUN cargo build --release -p runlab-app

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/runlab /usr/local/bin/runlab
ENV RUNLAB_DATA=/data GARMIN_URL=http://garmin-connect:8000 BIND=0.0.0.0:8080
EXPOSE 8080
CMD ["runlab"]
