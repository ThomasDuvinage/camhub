FROM mcr.microsoft.com/devcontainers/rust:1-trixie
RUN apt-get update && apt-get install -y --no-install-recommends \
        libudev-dev \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*
