# The registry app image, for production. Build from the repo root, which holds
# the workspace Cargo.toml and Cargo.lock: docker build -f registry/Dockerfile .
#
# How the build avoids listing workspace members. cargo loads every member, even
# for -p registry, so the build stage needs each member's Cargo.toml and target
# files. The root Cargo.toml is the only list of members, so this file does not
# repeat it. Instead the `members` stage copies the whole build context (less what
# the root .dockerignore excludes) and keeps the root Cargo.toml, Cargo.lock and
# every directory below the root that holds a Cargo.toml, skipping hidden
# directories. Every member is such a directory, so a new member needs no change
# here; a directory that holds a Cargo.toml but is not a member is copied too and
# cargo ignores it. The build stage copies only that result, so a change outside
# the crates (docs, the Flutter app) leaves its cargo layer cached. Another image
# built from this workspace can reuse the `members` stage as it is.

FROM debian:trixie-slim AS members
COPY . /context
RUN mkdir /workspace \
    && cd /context \
    && cp Cargo.toml Cargo.lock /workspace/ \
    && find . -name '.?*' -prune -o -path './*/*' -name Cargo.toml -printf '%h\0' \
       | xargs -0 -r cp -a --parents -t /workspace

# Bump this Rust tag together with RUST_VERSION in .devcontainer/Dockerfile and
# rust-version in the root Cargo.toml; .devcontainer/rust-version-check.sh fails CI
# if they differ.
FROM rust:1.93-slim-trixie AS build
WORKDIR /src
COPY --from=members /workspace ./
RUN cargo build --release --locked -p registry

FROM debian:trixie-slim
# A fixed UID, so volume ownership does not depend on the host.
RUN useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin registry \
    && mkdir /data && chown 10001 /data
COPY --from=build /src/target/release/registry /usr/local/bin/registry
ENV REGISTRY_ADDR=0.0.0.0:8080
ENV REGISTRY_DB_PATH=/data/registry.db
EXPOSE 8080
USER 10001
ENTRYPOINT ["/usr/local/bin/registry"]
