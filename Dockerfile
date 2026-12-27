# Servidor da Malha VPN. Uso: docker compose up -d
FROM rust:1-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p malha-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --home-dir /dados malha && chmod 700 /dados
COPY --from=build /src/target/release/malha-server /usr/local/bin/malha-server
USER malha
ENV MALHA_SERVER_DADOS=/dados
VOLUME /dados
EXPOSE 7878/udp 7879/tcp 7880/tcp
HEALTHCHECK --interval=30s --timeout=10s --start-period=10s CMD ["malha-server", "saude"]
ENTRYPOINT ["malha-server"]
CMD ["run"]
