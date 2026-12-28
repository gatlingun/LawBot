FROM node:22-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web ./
RUN npm run build

FROM rust:1-slim-bookworm AS server
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev make cmake && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release --locked -p server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 10001 app && mkdir /data && chown app /data && chmod 700 /data
WORKDIR /app
COPY --from=server /src/target/release/lawbot ./
COPY --from=web /web/dist web/dist
COPY packs packs
ENV DATA_DIR=/data BIND=0.0.0.0 PORT=4180
USER app
EXPOSE 4180
CMD ["./lawbot"]
