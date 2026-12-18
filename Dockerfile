FROM rust:1.94-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY web ./web
RUN cargo build --release --locked

FROM debian:bookworm-slim
LABEL org.opencontainers.image.source="https://github.com/daullmer/fuji-sd-nas-importer"
RUN groupadd --gid 10001 importer && useradd --uid 10001 --gid 10001 --no-create-home importer
COPY --from=build /app/target/release/fuji-sd-nas-importer /usr/local/bin/importer
COPY --chmod=755 docker/automount-entrypoint.sh /usr/local/bin/automount-entrypoint.sh
RUN mkdir /card
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/importer"]
