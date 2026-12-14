# Build context is the repository root, see docker-compose.yml.
FROM rust:1-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends \
        libudev-dev \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY cli cli
COPY dashboard dashboard
RUN cargo build --release --locked --workspace

FROM debian:trixie-slim
# The docker CLI and its plugins are only needed for `compose:` rules.
RUN apt-get update && apt-get install -y --no-install-recommends \
        libudev1 \
        docker-cli \
        docker-compose \
        docker-buildx \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/camhub /src/target/release/camhub-supervisor /src/target/release/camhub-dashboard /usr/local/bin/
WORKDIR /app
ENTRYPOINT ["camhub-supervisor"]
CMD ["run", "--config", "config/cameras.yaml"]
