# syntax=docker/dockerfile:1
# Multi-stage production container for WPRS (`wprs`).
# Build from the repository root:
#   docker build -f deploy/Dockerfile -t wprs:latest .

FROM rust:1-bookworm AS builder

ARG TARGETARCH
ARG WPRS_PREBUILT_VERSION=1.0.0
ARG WPRS_SHA256=""
ARG BUILD_FROM_SOURCE=0
ARG WPRS_FEATURES=""

WORKDIR /src

# Copy workspace manifests and source.
COPY Cargo.toml Cargo.lock LICENSE NOTICE ./
COPY crates ./crates
COPY wp-content ./wp-content
COPY assets ./assets
COPY deploy/entrypoint.sh ./deploy/entrypoint.sh

ENV CARGO_INCREMENTAL=0 \
    CARGO_PROFILE_RELEASE_LTO=false \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    set -eu; \
    case "${TARGETARCH:-$(uname -m)}" in \
      amd64|x86_64) rel_arch="x86_64" ;; \
      arm64|aarch64) rel_arch="aarch64" ;; \
      *) rel_arch="" ;; \
    esac; \
    mkdir -p /srv/bin /srv/stage/wp-content; \
    used_prebuilt=0; \
    if [ "${BUILD_FROM_SOURCE}" != "1" ] && [ -n "${WPRS_PREBUILT_VERSION}" ] && [ -n "${rel_arch}" ]; then \
      base_url="https://github.com/cullenwebber/wprs/releases/download/v${WPRS_PREBUILT_VERSION}"; \
      archive="wprs-${WPRS_PREBUILT_VERSION}-linux-${rel_arch}.tar.gz"; \
      url="${base_url}/${archive}"; \
      if curl -fsSL --retry 2 --max-time 60 "${url}" -o /tmp/wprs-prebuilt.tar.gz 2>/dev/null; then \
        expected_sha=""; \
        if [ -n "${WPRS_SHA256}" ]; then \
          expected_sha="${WPRS_SHA256}"; \
        elif curl -fsSL --retry 2 --max-time 30 "${url}.sha256" -o /tmp/wprs-prebuilt.tar.gz.sha256 2>/dev/null; then \
          expected_sha="$(awk '{print $1}' /tmp/wprs-prebuilt.tar.gz.sha256)"; \
        elif curl -fsSL --retry 2 --max-time 30 "${base_url}/SHA256SUMS.txt" -o /tmp/wprs-SHA256SUMS 2>/dev/null \
             || curl -fsSL --retry 2 --max-time 30 "${base_url}/SHA256SUMS" -o /tmp/wprs-SHA256SUMS 2>/dev/null; then \
          expected_sha="$(awk -v f="${archive}" '$2 == f || $2 == "*" f { print $1; exit }' /tmp/wprs-SHA256SUMS)"; \
        fi; \
        if [ -n "${expected_sha}" ] && printf '%s  /tmp/wprs-prebuilt.tar.gz\n' "${expected_sha}" | sha256sum -c - >/dev/null 2>&1; then \
          mkdir -p /tmp/wprs-prebuilt \
          && tar -xzf /tmp/wprs-prebuilt.tar.gz --strip-components=1 -C /tmp/wprs-prebuilt \
          && cp /tmp/wprs-prebuilt/bin/wprs /srv/bin/wprs \
          && chmod 0755 /srv/bin/wprs \
          && used_prebuilt=1; \
        fi; \
        rm -rf /tmp/wprs-prebuilt /tmp/wprs-prebuilt.tar.gz /tmp/wprs-prebuilt.tar.gz.sha256 /tmp/wprs-SHA256SUMS; \
      fi; \
    fi; \
    if [ "${used_prebuilt}" != "1" ]; then \
      if [ -n "${WPRS_FEATURES}" ]; then \
        cargo build --release --no-default-features --features "${WPRS_FEATURES}" --locked -p wprs --bin wprs; \
      else \
        cargo build --release --locked -p wprs --bin wprs; \
      fi; \
      cp /src/target/release/wprs /srv/bin/wprs; \
      strip /srv/bin/wprs; \
    fi; \
    cp -R /src/assets/. /srv/stage/; \
    cp -R /src/wp-content/. /srv/stage/wp-content/; \
    find /srv/stage/wp-content \( -name 'Cargo.toml' -o -name 'Cargo.lock' -o -name '*.rs' \) -delete; \
    find /srv/stage/wp-content -type d \( -name 'src' -o -name 'target' -o -name 'tests' -o -name 'uploads' -o -name 'cache' -o -name 'languages' -o -name 'database' \) -prune -exec rm -rf {} +

FROM ubuntu:24.04 AS runtime

ARG TARGETARCH
ARG LITESTREAM_VERSION=0.5.19
ARG LITESTREAM_SHA256=""
ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && case "${TARGETARCH:-$(uname -m)}" in \
         amd64|x86_64) ls_arch="x86_64" ;; \
         arm64|aarch64) ls_arch="arm64" ;; \
         *) echo "Unsupported arch: ${TARGETARCH:-$(uname -m)}" >&2; exit 1 ;; \
       esac \
    && ls_base="https://github.com/benbjohnson/litestream/releases/download/v${LITESTREAM_VERSION}" \
    && ls_archive="litestream-${LITESTREAM_VERSION}-linux-${ls_arch}.tar.gz" \
    && curl -fsSL "${ls_base}/${ls_archive}" -o /tmp/litestream.tar.gz \
    && if [ -n "${LITESTREAM_SHA256}" ]; then \
         printf '%s  %s\n' "${LITESTREAM_SHA256}" /tmp/litestream.tar.gz | sha256sum -c -; \
       elif curl -fsSL --retry 2 --max-time 30 "${ls_base}/checksums.txt" -o /tmp/litestream-checksums.txt 2>/dev/null \
            || curl -fsSL --retry 2 --max-time 30 "${ls_base}/SHA256SUMS" -o /tmp/litestream-checksums.txt 2>/dev/null; then \
         expected="$(awk -v f="${ls_archive}" '$2 == f || $2 == "*" f { print $1; exit }' /tmp/litestream-checksums.txt)"; \
         rm -f /tmp/litestream-checksums.txt; \
         if [ -n "${expected}" ]; then \
           printf '%s  %s\n' "${expected}" /tmp/litestream.tar.gz | sha256sum -c -; \
         fi; \
       fi \
    && tar -xzf /tmp/litestream.tar.gz -C /usr/local/bin litestream \
    && rm -f /tmp/litestream.tar.gz \
    && chmod 0755 /usr/local/bin/litestream \
    && groupadd --system --gid 1001 wprs \
    && useradd --system --uid 1001 --gid wprs --home-dir /srv/wprs --shell /usr/sbin/nologin wprs

WORKDIR /srv/wprs

COPY --from=builder /srv/bin/wprs /usr/local/bin/wprs
COPY --from=builder /src/deploy/entrypoint.sh /usr/local/bin/wprs-entrypoint.sh
COPY --from=builder /src/LICENSE /srv/wprs/LICENSE
COPY --from=builder /src/NOTICE /srv/wprs/NOTICE
COPY --from=builder /srv/stage/ /srv/wprs/

RUN chmod 0755 /usr/local/bin/wprs /usr/local/bin/wprs-entrypoint.sh \
    && mkdir -p /srv/wprs/wp-content/uploads \
             /srv/wprs/wp-content/database \
             /srv/wprs/wp-content/languages \
             /srv/wprs/wp-content/cache \
             /srv/wprs/wp-content/upgrade \
             /srv/wprs/wp-content/plugins \
             /srv/wprs/wp-content/themes \
             /var/log/wprs \
    && chown -R wprs:wprs /srv/wprs/wp-content/uploads \
                          /srv/wprs/wp-content/database \
                          /srv/wprs/wp-content/languages \
                          /srv/wprs/wp-content/cache \
                          /srv/wprs/wp-content/upgrade \
                          /srv/wprs/wp-content/plugins \
                          /srv/wprs/wp-content/themes \
                          /var/log/wprs

USER wprs

EXPOSE 8080

HEALTHCHECK --interval=15s --timeout=3s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:${PORT:-8080}/__wprs/health >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/wprs-entrypoint.sh"]
CMD []
