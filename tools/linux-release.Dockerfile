# Build against Debian 12's glibc 2.36 even on newer CI runners.
FROM ruby:4.0-bookworm

RUN apt-get update -qq && apt-get install -y --no-install-recommends \
    patchelf llvm-19-dev libssl-dev libffi-dev libyaml-dev libxml2-dev libzstd-dev libedit-dev \
    && rm -rf /var/lib/apt/lists/*

ENV LLVM_CONFIG=llvm-config-19 CARGO_HOME=/opt/cargo RUSTUP_HOME=/opt/rustup
RUN curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs -o /tmp/rustup.sh \
    && sh /tmp/rustup.sh -y --profile minimal --no-modify-path
ENV PATH="/opt/cargo/bin:${PATH}"
