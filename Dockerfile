FROM rust:1-bookworm AS builder
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY .agents ./.agents
COPY dashboard ./dashboard
RUN cargo build --release --locked

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /nonexistent --shell /usr/sbin/nologin fxckbot \
    && install -d -o 10001 -g 10001 -m 700 /data
COPY --from=builder /build/target/release/fxck-bot /usr/local/bin/fxck-bot
ENV DASHBOARD_DB_PATH=/data/fxck-bot.sqlite
ENV TRIAGE_DB_PATH=/data/triage.sqlite
VOLUME /data
USER 10001:10001
EXPOSE 3000 3001
ENTRYPOINT ["/usr/local/bin/fxck-bot"]
