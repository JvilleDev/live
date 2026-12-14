# Build from the repository root: docker build -f crates/live-bot/Dockerfile .
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/live-bot crates/live-bot
COPY crates/live-twitch crates/live-twitch
# The rest of the workspace is the Windows app: leave only what the bot needs.
RUN sed -i 's|members = \["crates/\*"\]|members = ["crates/live-bot", "crates/live-twitch"]|' Cargo.toml \
    && cargo build --release -p live-bot

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home bot && mkdir /data && chown bot /data
COPY --from=build /src/target/release/live-bot /usr/local/bin/live-bot
USER bot
ENV DATA_DIR=/data
VOLUME /data
CMD ["live-bot"]
