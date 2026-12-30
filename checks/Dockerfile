# Linux for the checks Windows can't run: coverage, Miri and fuzzing (scripts/check.sh builds and uses it).
FROM rust:1-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends \
    libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libudev-dev libdbus-1-dev libasound2-dev pkg-config \
  && rm -rf /var/lib/apt/lists/*
RUN rustup component add llvm-tools \
  && rustup toolchain install nightly --profile minimal -c miri -c rust-src \
  && cargo install --locked cargo-llvm-cov cargo-fuzz
WORKDIR /repo
