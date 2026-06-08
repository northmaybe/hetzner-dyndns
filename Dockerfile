# --- Build stage ---
FROM rust:1.94-bookworm AS builder
WORKDIR /app

# cmake is required to build aws-lc-sys (reqwest's rustls crypto provider).
RUN apt-get update && apt-get install -y --no-install-recommends cmake \
    && rm -rf /var/lib/apt/lists/*

# Cache dependency compilation: build with a stub main, then the real sources.
COPY Cargo.toml Cargo.lock* ./
RUN mkdir src && echo "fn main() {}" > src/main.rs && cargo build --release && rm -rf src

COPY src ./src
# Touch so cargo rebuilds the real binary (mtime changed by COPY).
RUN touch src/main.rs && cargo build --release

# --- Runtime stage ---
FROM debian:bookworm-slim
# reqwest verifies TLS against the OS trust store (rustls-native-certs).
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --no-create-home app
COPY --from=builder /app/target/release/hetzner-dyndns /usr/local/bin/hetzner-dyndns
USER app
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/hetzner-dyndns"]
