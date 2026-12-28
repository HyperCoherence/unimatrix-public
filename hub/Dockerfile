# Build context is the repository root.
FROM rust:1.93-bookworm AS build
WORKDIR /src
COPY crates ./crates
COPY hub ./hub
# VERSION is only in the public repository. The brackets let the build go on where there is none.
COPY Cargo.lock VERSIO[N] ./
# The desktop programs are not part of this image, so use a smaller workspace.
RUN printf '[workspace]\nresolver = "2"\nmembers = ["crates/protocol", "crates/version", "hub"]\n\n' > Cargo.toml.head
# The build has no Git checkout, so its version and the commit it is made from
# are passed in (docker-compose.yml, packaging/version.sh). Without a version,
# the one in VERSION counts.
ARG UNIMATRIX_VERSION=
ARG UNIMATRIX_COMMIT=
ENV UNIMATRIX_VERSION=$UNIMATRIX_VERSION UNIMATRIX_COMMIT=$UNIMATRIX_COMMIT
COPY Cargo.toml ./Cargo.toml.full
RUN sed -n '/^\[workspace.dependencies\]/,$p' Cargo.toml.full > Cargo.toml.deps \
 && cat Cargo.toml.head Cargo.toml.deps > Cargo.toml \
 && cargo build --release -p unimatrix-hub

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --create-home --uid 10001 hub \
 && mkdir /data && chown hub /data
COPY --from=build /src/target/release/unimatrix-hub /usr/local/bin/unimatrix-hub
USER hub
ENV HUB_DB=/data/hub.db HUB_ADDR=0.0.0.0:8787
VOLUME /data
EXPOSE 8787
CMD ["unimatrix-hub"]
