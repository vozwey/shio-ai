FROM docker.io/library/rust:1-bookworm AS source
WORKDIR /src
COPY . .

# podman build --target test .
FROM source AS test
RUN cargo test --locked

FROM source AS build
RUN cargo build --release --locked

FROM docker.io/library/debian:bookworm-slim
COPY --from=build /src/target/release/shio-ai /usr/local/bin/shio-ai
WORKDIR /data
ENTRYPOINT ["shio-ai", "/etc/shio/config.toml"]
