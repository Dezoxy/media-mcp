FROM rust:1.101.0-slim-trixie@sha256:80ef3a39857119e38e07dec5b547e64e0834a0454a94786fd3b4addf82d18f97 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
ARG APP_VERSION=dev
RUN APP_VERSION="${APP_VERSION}" cargo build --locked --release

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
ARG APP_VERSION=dev
LABEL org.opencontainers.image.title="media-mcp" \
      org.opencontainers.image.version="${APP_VERSION}"
COPY --from=build /build/target/release/media-mcp /usr/local/bin/media-mcp
# Keep locked dependencies visible to scanners and SBOM generators.
COPY Cargo.lock /usr/share/doc/media-mcp/Cargo.lock
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/media-mcp"]
