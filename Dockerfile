FROM rust:1-bookworm AS builder
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY .agents ./.agents
RUN cargo build --release --locked

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /nonexistent --shell /usr/sbin/nologin fxckbot
COPY --from=builder /build/target/release/fxck-bot /usr/local/bin/fxck-bot
USER 10001:10001
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/fxck-bot"]
