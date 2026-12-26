FROM rust:1.85-slim AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

RUN cargo build --release -p mnemosyne-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app

COPY --from=builder /app/target/release/mnemosyne-server /usr/local/bin/mnemosyne-server

ENV BIND_ADDR=0.0.0.0:8080
EXPOSE 8080

CMD ["mnemosyne-server"]
