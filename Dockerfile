# Сборка полностью статичного бинаря (musl); рантайм-образ — пустой scratch:
# в нём нет ни libc, ни шелла, ни CA-сертификатов (корни зашиты в бинарь).
#   docker build -t shio-ai .
#   docker run --rm --env-file .env -v "$PWD/data:/data" -w /data shio-ai
# (--env-file, а не COPY .env: секреты не должны попадать в образ.)
FROM rust:alpine AS builder
RUN apk add --no-cache musl-dev perl
WORKDIR /src
COPY . .
RUN cargo build --release --target x86_64-unknown-linux-musl

FROM scratch
COPY --from=builder /src/target/x86_64-unknown-linux-musl/release/shio-ai /shio-ai
ENTRYPOINT ["/shio-ai"]
