# syntax=docker/dockerfile:1
# Build from the repository root: docker build -f crates/live-bot/Dockerfile .
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/live-bot crates/live-bot
COPY crates/live-twitch crates/live-twitch
# The workspace's release settings are for the app. The bot mostly waits, so build it quickly.
ENV CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_DEBUG=0
# The rest of the workspace is the Windows app: leave only what the bot needs.
# The caches keep dependencies compiled between deployments; the binary is copied out of them.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    sed -i 's|members = \["crates/\*"\]|members = ["crates/live-bot", "crates/live-twitch"]|' Cargo.toml \
    && cargo build --release -p live-bot \
    && cp target/release/live-bot /live-bot

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home bot && mkdir /data && chown bot /data
COPY --from=build /live-bot /usr/local/bin/live-bot
USER bot
ENV DATA_DIR=/data
VOLUME /data
CMD ["live-bot"]
