# What packaging/build-local.sh builds the Linux server packages in: the Bridge Service for a
# server and the Task Hub. Ubuntu 22.04, as the Release workflow's Linux job, so the packages
# ask for the same glibc.
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake git curl ca-certificates pkg-config && rm -rf /var/lib/apt/lists/*
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
ENV PATH=/root/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
RUN cargo install cargo-deb@3.8.0 --locked
