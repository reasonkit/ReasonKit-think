FROM rust:1.95-slim AS builder

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release

FROM debian:bookworm-slim AS runtime

RUN useradd --system --create-home --home-dir /home/reasonkit reasonkit
COPY --from=builder /src/target/release/reasonkit-think-mcp /usr/local/bin/reasonkit-think-mcp

USER reasonkit
ENV RUST_LOG=info
ENV TMPDIR=/tmp

ENTRYPOINT ["/usr/local/bin/reasonkit-think-mcp"]
