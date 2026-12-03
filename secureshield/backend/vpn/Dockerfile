# SecureShield demo VPN gateway. Build context: the secureshield/ directory.
#   docker compose -f backend/vpn/docker-compose.yml up --build
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --locked --release -p ss-gateway

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends iproute2 nftables ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/ss-gateway /usr/local/bin/ss-gateway
# Responder mode needs no privileges; --nat needs NET_ADMIN and /dev/net/tun.
ENTRYPOINT ["/usr/local/bin/ss-gateway", "--bind", "0.0.0.0"]
CMD ["--demo", "all"]
