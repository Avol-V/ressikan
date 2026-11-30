# syntax=docker/dockerfile:1

# Build stage: Alpine, where musl is the native C library, so the result is
# one statically linked binary. The stable toolchain of the image is used:
# rust-toolchain.toml (nightly, for rustfmt only) is not copied.
FROM rust:1-alpine AS build
WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

# The caches keep the downloaded crates and the compiled dependencies between
# builds; the binary is copied out of the cache mount to stay in the layer.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
	--mount=type=cache,target=/build/target \
	cargo build --release --locked --bin ressikan \
	&& cp target/release/ressikan /ressikan

# The final image has no shell to create a directory in, so the data
# directory of the unprivileged user is prepared here.
RUN mkdir /data && chown 65532:65532 /data

# Runtime stage: the binary and nothing else. Templates, styles and scripts
# are inside the binary, and SQLite is compiled into it.
FROM scratch

COPY --from=build /ressikan /ressikan
COPY --from=build --chown=65532:65532 /data /data

ENV RESSIKAN_DATA_DIR=/data \
	RESSIKAN_LISTEN=0.0.0.0:4817

USER 65532:65532

VOLUME /data
EXPOSE 4817

ENTRYPOINT ["/ressikan"]
CMD ["serve"]
