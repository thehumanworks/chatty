FROM rust:1.99.1-slim-bookworm@sha256:f2c004e3d2d8b547e8cf7ffbc29205385f4e71d23e53e4e383065db5e9f822cd

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
       build-essential ca-certificates curl git jq pkg-config python3 ripgrep sqlite3 \
    && rm -rf /var/lib/apt/lists/* \
    && rustup component add clippy rustfmt \
    && useradd --create-home --uid 1000 --shell /bin/bash agent \
    && install -d -o agent -g agent /workspace /home/agent/.cargo

ENV HOME=/home/agent CARGO_HOME=/home/agent/.cargo
ENV PATH="${CARGO_HOME}/bin:${PATH}"
USER agent
WORKDIR /workspace

# Keep the registry in the image under the same user who will edit and build.
COPY --chown=agent:agent . .
RUN test "$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)" = "$RUST_VERSION" \
    && cargo fetch --locked

ENV CARGO_NET_OFFLINE=true
CMD ["/bin/bash"]
