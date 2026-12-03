# SecureShield account / licensing / reputation API (ADR-0016).
# Build context: the secureshield/ directory.
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --locked --release -p ss-api

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home /nonexistent ssapi \
 && mkdir -p /keys && chown ssapi /keys
COPY --from=build /src/target/release/ss-api /usr/local/bin/ss-api
USER ssapi
ENTRYPOINT ["/usr/local/bin/ss-api"]
CMD ["serve"]
