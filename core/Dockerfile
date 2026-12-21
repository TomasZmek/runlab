FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/runlab /usr/local/bin/runlab
ENV RUNLAB_DATA=/data SIDECAR_URL=http://sidecar:8001 BIND=0.0.0.0:8080
EXPOSE 8080
CMD ["runlab"]
