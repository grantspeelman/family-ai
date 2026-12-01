# The family app image, for production: the Rust service that runs on each
# family's Machine. Build from the repo root, which holds the workspace Cargo.toml
# and Cargo.lock: docker build -f family-app/Dockerfile .
#
# The `members` stage is the same as in registry/Dockerfile, which explains it: it
# keeps the root Cargo.toml, Cargo.lock and every directory below the root that
# holds a Cargo.toml, so a new workspace member needs no change here.

FROM debian:trixie-slim AS members
COPY . /context
RUN mkdir /workspace \
    && cd /context \
    && cp Cargo.toml Cargo.lock /workspace/ \
    && find . -name '.?*' -prune -o -path './*/*' -name Cargo.toml -printf '%h\0' \
       | xargs -0 -r cp -a --parents -t /workspace

# Bump this Rust tag together with RUST_VERSION in .devcontainer/Dockerfile, the
# rust tag in registry/Dockerfile and rust-version in the root Cargo.toml;
# .devcontainer/rust-version-check.sh fails CI if they differ.
FROM rust:1.93-slim-trixie AS build
WORKDIR /src
COPY --from=members /workspace ./
RUN cargo build --release --locked -p family-app

FROM debian:trixie-slim
# A fixed UID, so volume ownership does not depend on the host. The app needs
# FAMILY_APP_DATA_DIR to name an existing directory; /data is that directory, owned
# by the app's user, so a plain `docker run` starts. A Machine mounts its volume there.
RUN useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin family-app \
    && mkdir /data && chown 10001 /data
COPY --from=build /src/target/release/family-app /usr/local/bin/family-app
ENV FAMILY_APP_ADDR=0.0.0.0:8080
ENV FAMILY_APP_DATA_DIR=/data
EXPOSE 8080
USER 10001
ENTRYPOINT ["/usr/local/bin/family-app"]
