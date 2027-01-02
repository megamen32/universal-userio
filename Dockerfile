FROM node:22-slim AS node

FROM golang:1.26.1-trixie AS dion-call-build
WORKDIR /build
COPY tools/dion-call-helper /build
RUN CGO_ENABLED=0 GOMAXPROCS=2 go build -p 2 -trimpath -ldflags="-s -w" -o /out/userio-dion-call-helper .

FROM rust:1.95-trixie AS ocr-build
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY tools/userio-ocr /build
RUN cargo build --release --locked && sh download-models.sh /models

FROM rust:1.95-trixie AS telegram-rust-build
RUN apt-get update && apt-get install -y --no-install-recommends clang libclang-dev cmake pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY connectors/telegram-grammers /build
RUN cargo build --release --locked --bin userio-telegram-grammers

FROM rust:1.95-trixie AS mcp-facade-build
WORKDIR /build
COPY rust/userio-mcp-facade/Cargo.toml rust/userio-mcp-facade/Cargo.lock /build/
COPY rust/userio-mcp-facade/src /build/src
RUN cargo build --release --locked --bin userio-mcp-facade

FROM rust:1.95-trixie AS archive-intake-build
WORKDIR /build
COPY tools/userio-archive-intake /build
RUN cargo build --release --locked
# Build the same mandatory, locked ABI3 wheel as a source installation.
# Both Python image layouts consume this one package, not an ambient .so.
FROM rust:1.95-trixie AS native-core-wheel
RUN apt-get update && apt-get install -y --no-install-recommends python3 python3-venv ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY pyproject.toml setup.cfg MANIFEST.in LICENSE /build/
COPY src /build/src
COPY rust/userio-core/Cargo.toml rust/userio-core/Cargo.lock /build/rust/userio-core/
COPY rust/userio-core/src /build/rust/userio-core/src
COPY rust/userio-core/tests/fixtures/unicode-15.0.0 /build/rust/userio-core/tests/fixtures/unicode-15.0.0
COPY rust/userio-core-python/Cargo.toml rust/userio-core-python/Cargo.lock /build/rust/userio-core-python/
COPY rust/userio-core-python/src /build/rust/userio-core-python/src
COPY rust/userio-provider-http/Cargo.toml rust/userio-provider-http/Cargo.lock /build/rust/userio-provider-http/
COPY rust/userio-provider-http/src /build/rust/userio-provider-http/src
RUN python3 -m venv /tmp/userio-wheel-venv \
    && PYO3_BUILD_EXTENSION_MODULE=1 /tmp/userio-wheel-venv/bin/python -m pip wheel --no-deps --wheel-dir /out/userio-wheel .

# Mail client with the exact version and features the running service uses.
# Build the inactive standalone executable with its existing locked inputs.
# The Python backend remains the selected entrypoint.
FROM rust:1.95-trixie AS native-server-build
WORKDIR /build
COPY rust/userio-native-server/Cargo.toml rust/userio-native-server/Cargo.lock /build/
COPY rust/userio-native-server/src /build/src
COPY rust/userio-native-server/src/protected_descriptor_primitives.rs rust/userio-native-server/src/gmail_account_list_custody.rs rust/userio-native-server/src/gmail_mailbox_config_custody.rs rust/userio-native-server/src/gmail_mailbox_identity.rs /userio-native-server/src/
# Keep the Cargo ../userio-core path dependency in its exact sibling layout.
COPY rust/userio-core/Cargo.toml rust/userio-core/Cargo.lock /userio-core/
COPY rust/userio-core/src /userio-core/src
COPY rust/userio-core/tests/fixtures/unicode-15.0.0 /userio-core/tests/fixtures/unicode-15.0.0
COPY rust/userio-read-store/Cargo.toml rust/userio-read-store/Cargo.lock /userio-read-store/
COPY rust/userio-read-store/src /userio-read-store/src
COPY rust/userio-provider-http/Cargo.toml rust/userio-provider-http/Cargo.lock /userio-provider-http/
COPY rust/userio-provider-http/src /userio-provider-http/src
COPY rust/userio-max-adapter/Cargo.toml rust/userio-max-adapter/Cargo.lock /userio-max-adapter/
COPY rust/userio-yandex-adapter/Cargo.toml rust/userio-yandex-adapter/Cargo.lock /userio-yandex-adapter/
COPY rust/userio-max-adapter/src /userio-max-adapter/src
COPY rust/userio-yandex-adapter/src /userio-yandex-adapter/src
COPY src/universal_userio/static/index.html src/universal_userio/static/landing.html /src/universal_userio/static/
COPY src/universal_userio/static/connect-accounts.html src/universal_userio/static/docs.html src/universal_userio/static/connect-mcp.html src/universal_userio/static/connect-phone.html /src/universal_userio/static/
COPY src/universal_userio/static/assets/userio-onboarding.css src/universal_userio/static/assets/userio-onboarding-theme.js src/universal_userio/static/assets/index-BxuAv54N.js src/universal_userio/static/assets/index-DClPV7ZK.css src/universal_userio/static/assets/geist-cyrillic-ext-wght-normal-DjL33-gN.woff2 src/universal_userio/static/assets/geist-cyrillic-wght-normal-BEAKL7Jp.woff2 src/universal_userio/static/assets/geist-latin-ext-wght-normal-DC-KSUi6.woff2 src/universal_userio/static/assets/geist-latin-wght-normal-BgDaEnEv.woff2 src/universal_userio/static/assets/geist-vietnamese-wght-normal-6IgcOCM7.woff2 /src/universal_userio/static/assets/
# The standalone candidate uses the exact audited bundled SQLite source in
# Cargo.lock. No system SQLite fallback or ambient SQLite compiler flags.
RUN apt-get update && apt-get install -y --no-install-recommends binutils pkg-config && rm -rf /var/lib/apt/lists/*
ENV LIBSQLITE3_SYS_USE_PKG_CONFIG=0
RUN test -z "${LIBSQLITE3_FLAGS:-}${SQLITE_MAX_VARIABLE_NUMBER:-}${SQLITE_MAX_EXPR_DEPTH:-}${SQLITE_MAX_COLUMN:-}${CFLAGS:-}${CPPFLAGS:-}"
# SQLite defaults to 0 later in its Unix VFS implementation, after the
# compile-options table. Make that same reviewed value visible to diagnostics.
ENV LIBSQLITE3_FLAGS=SQLITE_ENABLE_LOCKING_STYLE=0
RUN cargo build --release --locked --bin userio-native-server --features audited-writer-sqlite,configured-metadata-transport,max-native-provider-config,gmail-native-imap,gmail-native-smtp,matrix-native-provider-config,vk-native-provider-config,yandex-native-provider-config,whatsapp-native-draft-send,sms-native-draft-send,telegram-native-registry-http,gmail-mailbox-config,sms-native-provider-config,sms-native-history-provider,semantic-provider-endpoint,semantic-qdrant-keyed-reqwest
# Provenance of this exact built executable, not an attestation of live writer
# authority or recovery. The diagnostic opens no database or listener.
RUN set -eu; binary=/build/target/release/userio-native-server; \
    readelf -d "$binary" > /tmp/userio-native-dynamic.txt; \
    if grep -Eiq 'NEEDED.*sqlite' /tmp/userio-native-dynamic.txt; then exit 1; else test "$?" -eq 1; fi; \
    test "$("$binary" --check-audited-writer-sqlite)" = AUDITED_WRITER_SQLITE=compatible; \
    digest="$(sha256sum "$binary" | cut -d ' ' -f1)"; \
    printf '%s\n' sqlite_binding=libsqlite3-sys@0.35.0 sqlite_linkage=static sqlite_runtime_metadata=compatible "native_server_sha256=$digest" > /build/native-writer-sqlite-manifest.txt; \
    rm /tmp/userio-native-dynamic.txt

# Explicitly selected native runtime image; the historical Python targets
# and default final image stay unchanged. Startup requires the existing
# configured DB/auth environment and binds only the ordinary IPv4 loopback.
# It cannot claim writer/provider readiness.
FROM debian:trixie-slim AS native-server
RUN apt-get update && apt-get install -y --no-install-recommends libsqlite3-0 libatomic1 libstdc++6 ca-certificates && rm -rf /var/lib/apt/lists/*
# Retain the same locked connector built for the existing backend. Presence
# is not launch authority: no connector configuration/data is bundled.
COPY --from=telegram-rust-build --chmod=0755 /build/target/release/userio-telegram-grammers /usr/local/bin/userio-telegram-grammers
COPY --from=telegram-rust-build --chmod=0644 /build/Cargo.toml /build/Cargo.lock /opt/userio-telegram-grammers/
COPY --from=telegram-rust-build --chmod=u=rwX,go=rX /build/src /opt/userio-telegram-grammers/src
COPY --from=native-server-build --chmod=0755 /build/target/release/userio-native-server /usr/local/bin/userio-native-server
COPY --from=native-server-build --chmod=0644 /build/native-writer-sqlite-manifest.txt /opt/universal-userio/native-core-source/native-writer-sqlite-manifest.txt
COPY --from=native-server-build --chmod=0644 /build/Cargo.toml /build/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-native-server/
COPY --from=native-server-build --chmod=u=rwX,go=rX /build/src /opt/universal-userio/native-core-source/rust/userio-native-server/src
COPY --from=native-server-build --chmod=0644 /userio-read-store/Cargo.toml /userio-read-store/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-read-store/
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-read-store/src /opt/universal-userio/native-core-source/rust/userio-read-store/src
COPY --from=native-server-build --chmod=0644 /userio-provider-http/Cargo.toml /userio-provider-http/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-provider-http/
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-provider-http/src /opt/universal-userio/native-core-source/rust/userio-provider-http/src
COPY --from=native-server-build --chmod=0644 /userio-max-adapter/Cargo.toml /userio-max-adapter/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-max-adapter/
COPY --from=native-server-build --chmod=0644 /userio-yandex-adapter/Cargo.toml /userio-yandex-adapter/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-yandex-adapter/
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-max-adapter/src /opt/universal-userio/native-core-source/rust/userio-max-adapter/src
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-yandex-adapter/src /opt/universal-userio/native-core-source/rust/userio-yandex-adapter/src
COPY --from=native-server-build --chmod=u=rwX,go=rX /src/universal_userio/static /opt/universal-userio/src/universal_userio/static
COPY --from=native-server-build --chmod=0644 /userio-core/Cargo.toml /userio-core/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-core/
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-core/src /opt/universal-userio/native-core-source/rust/userio-core/src
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-core/tests/fixtures/unicode-15.0.0 /opt/universal-userio/native-core-source/rust/userio-core/tests/fixtures/unicode-15.0.0
RUN test -x /usr/local/bin/userio-native-server \
    && test -x /usr/local/bin/userio-telegram-grammers \
    && ldd /usr/local/bin/userio-telegram-grammers > /tmp/telegram-connector-libs \
    && ! grep -F 'not found' /tmp/telegram-connector-libs \
    && rm /tmp/telegram-connector-libs \
    && chmod 0755 /opt/userio-telegram-grammers /opt/universal-userio \
        /opt/universal-userio/native-core-source /opt/universal-userio/native-core-source/rust \
        /opt/universal-userio/native-core-source/rust/userio-native-server \
        /opt/universal-userio/native-core-source/rust/userio-core \
        /opt/universal-userio/native-core-source/rust/userio-read-store \
        /opt/universal-userio/native-core-source/rust/userio-provider-http \
        /opt/universal-userio/native-core-source/rust/userio-max-adapter \
        /opt/universal-userio/native-core-source/rust/userio-yandex-adapter \
        /opt/universal-userio/src /opt/universal-userio/src/universal_userio \
    && sha256sum /usr/local/bin/userio-native-server /usr/local/bin/userio-telegram-grammers > /opt/universal-userio/native-core-source/native-server.sha256 \
    && find /opt/universal-userio/native-core-source/rust/userio-native-server /opt/universal-userio/native-core-source/rust/userio-core /opt/universal-userio/native-core-source/rust/userio-read-store /opt/universal-userio/native-core-source/rust/userio-provider-http /opt/universal-userio/native-core-source/rust/userio-max-adapter /opt/universal-userio/native-core-source/rust/userio-yandex-adapter /opt/userio-telegram-grammers -type f -exec sha256sum {} + > /opt/universal-userio/native-core-source/native-server-sources.sha256 \
    && find /opt/universal-userio/src/universal_userio/static -type f -exec sha256sum {} + >> /opt/universal-userio/native-core-source/native-server-sources.sha256 \
    && test -s /opt/universal-userio/native-core-source/native-server-sources.sha256 \
    && chmod 0644 /opt/universal-userio/native-core-source/native-server.sha256 \
        /opt/universal-userio/native-core-source/native-server-sources.sha256
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/userio-native-server"]
CMD ["--configured-metadata", "--legacy-loopback-env"]

FROM rust:1.95-trixie AS himalaya-build
RUN cargo install himalaya --version 2.0.0 --locked --root /out

# Only the `asterisk -rx` client: it talks to a PBX on the host through
# /run/asterisk. The package and its library closure come from Ubuntu, so the
# build needs no installed PBX. Glibc stays with the final image.
FROM ubuntu:22.04 AS asterisk-client
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends asterisk \
    && mkdir -p /out/asterisk-libs && cp /usr/sbin/asterisk /out/asterisk \
    && ldd /usr/sbin/asterisk | awk '$2 == "=>" && $3 ~ /^\// {print $3}' \
        | grep -Ev '/lib(c|m|pthread|rt|dl)\.so' | xargs -I{} cp -L {} /out/asterisk-libs/ \
    && chmod 0755 /out/asterisk && chmod 0644 /out/asterisk-libs/*

FROM python:3.12-slim-trixie AS backend
ENV PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 \
    PYTHONPATH=/opt/universal-userio/src \
    OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
RUN apt-get update && apt-get install -y --no-install-recommends \
    age ca-certificates openssh-client util-linux git libatomic1 libstdc++6 libsqlite3-0 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 1000 roomhacker && useradd -u 1000 -g 1000 -m roomhacker
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s /usr/local/bin/node /usr/bin/node \
    && ln -s /usr/local/lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && git config --global url.https://github.com/.insteadOf ssh://git@github.com/
WORKDIR /opt/universal-userio
COPY --from=archive-intake-build /build/target/release/userio-agentcall-archive /usr/local/bin/userio-agentcall-archive
COPY --from=ocr-build /build/target/release/userio-ocr /opt/userio-ocr/userio-ocr
COPY --from=ocr-build /models /opt/userio-ocr/models
COPY --from=dion-call-build /out/userio-dion-call-helper /opt/userio-dion-call-helper
COPY --from=telegram-rust-build /build/target/release/userio-telegram-grammers /usr/local/bin/userio-telegram-grammers
COPY --from=telegram-rust-build /build/Cargo.toml /build/Cargo.lock /opt/userio-telegram-grammers/
COPY --from=telegram-rust-build /build/src /opt/userio-telegram-grammers/src
COPY --from=mcp-facade-build --chmod=0755 /build/target/release/userio-mcp-facade /usr/local/bin/userio-mcp-facade
COPY --from=native-server-build --chmod=0755 /build/target/release/userio-native-server /usr/local/bin/userio-native-server
COPY --from=native-server-build --chmod=0644 /build/native-writer-sqlite-manifest.txt /opt/universal-userio/native-core-source/native-writer-sqlite-manifest.txt
COPY --from=native-server-build --chmod=0644 /build/Cargo.toml /build/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-native-server/
COPY --from=native-server-build --chmod=u=rwX,go=rX /build/src /opt/universal-userio/native-core-source/rust/userio-native-server/src
COPY --from=native-server-build --chmod=0644 /userio-read-store/Cargo.toml /userio-read-store/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-read-store/
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-read-store/src /opt/universal-userio/native-core-source/rust/userio-read-store/src
COPY --from=native-server-build --chmod=0644 /userio-provider-http/Cargo.toml /userio-provider-http/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-provider-http/
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-provider-http/src /opt/universal-userio/native-core-source/rust/userio-provider-http/src
COPY --from=native-server-build --chmod=0644 /userio-max-adapter/Cargo.toml /userio-max-adapter/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-max-adapter/
COPY --from=native-server-build --chmod=0644 /userio-yandex-adapter/Cargo.toml /userio-yandex-adapter/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-yandex-adapter/
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-max-adapter/src /opt/universal-userio/native-core-source/rust/userio-max-adapter/src
COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-yandex-adapter/src /opt/universal-userio/native-core-source/rust/userio-yandex-adapter/src
COPY --chmod=0644 deploy/containers/check_userio_native_server.py /opt/universal-userio/native-core-source/check_userio_native_server.py
RUN python -I /opt/universal-userio/native-core-source/check_userio_native_server.py
COPY deploy/containers/requirements.txt /tmp/userio-requirements.txt
RUN pip install --no-cache-dir -r /tmp/userio-requirements.txt
# Release contexts may be extracted under umask 077. Set program modes on
# copy so uid 1000 can load code without copying up installed node_modules.
COPY --chmod=0644 deploy/whatsapp-qr-connector/package*.json /opt/userio-whatsapp-qr/
RUN cd /opt/userio-whatsapp-qr && npm ci --omit=dev --no-audit --no-fund \
    && mkdir -p /opt/userio-matrix-bridge /run/userio /opt/userio-migration-deps
COPY --chmod=0644 pyproject.toml setup.cfg MANIFEST.in /opt/universal-userio/
COPY --chmod=u=rwX,go=rX src /opt/universal-userio/src
# Install the locked wheel (including the extension) through package metadata.
# Retain its exact build inputs for the existing source-hash preflight.
COPY --from=native-core-wheel /out/userio-wheel/ /tmp/userio-wheel/
RUN pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl && rm -rf /tmp/userio-wheel
COPY --from=native-core-wheel --chmod=0644 /build/rust/userio-core/Cargo.toml /build/rust/userio-core/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-core/
COPY --from=native-core-wheel --chmod=u=rwX,go=rX /build/rust/userio-core/src /opt/universal-userio/native-core-source/rust/userio-core/src
COPY --from=native-core-wheel --chmod=u=rwX,go=rX /build/rust/userio-core/tests/fixtures/unicode-15.0.0 /opt/universal-userio/native-core-source/rust/userio-core/tests/fixtures/unicode-15.0.0
COPY --from=native-core-wheel --chmod=0644 /build/rust/userio-core-python/Cargo.toml /build/rust/userio-core-python/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-core-python/
COPY --from=native-core-wheel --chmod=u=rwX,go=rX /build/rust/userio-core-python/src /opt/universal-userio/native-core-source/rust/userio-core-python/src
COPY --chmod=0644 deploy/containers/check_userio_core.py /opt/universal-userio/native-core-source/check_userio_core.py
COPY --chmod=0644 scripts/check_installed_native_core.py /opt/universal-userio/native-core-source/check_installed_native_core.py
RUN python -I /opt/universal-userio/native-core-source/check_userio_core.py \
    && python -I /opt/universal-userio/native-core-source/check_installed_native_core.py
COPY --chmod=u=rwX,go=rX deploy/whatsapp-qr-connector /opt/userio-whatsapp-qr
COPY --chmod=0644 deploy/matrix-provider-bridge/bridge.py /opt/userio-matrix-bridge/bridge.py
COPY --from=himalaya-build /out/bin/himalaya /opt/userio-migration-deps/himalaya
COPY --from=asterisk-client /out/ /opt/userio-migration-deps/
# Optional installation add-ons stay outside the public source package.
COPY --chmod=u=rwX,go=rX deploy/containers/external/ /opt/userio-migration-deps/
# Keep the deployed standalone entry and its sibling modules together, including
# direct public-clone image builds that do not use the release context helper.
COPY --chmod=0755 scripts/userio_hermes_dispatcher.py /opt/userio-migration-deps/userio_hermes_dispatcher.py
COPY --chmod=u=rwX,go=rX scripts/userio_hermes_dispatcher_lib/ /opt/userio-migration-deps/userio_hermes_dispatcher_lib/
COPY --chmod=0644 deploy/containers/release.jso[n] /opt/universal-userio/.userio-release.json
COPY deploy/universal-userio-gmail-password /usr/local/bin/universal-userio-gmail-password
RUN printf '#!/bin/sh\nLD_LIBRARY_PATH=/opt/userio-migration-deps/asterisk-libs exec /opt/userio-migration-deps/asterisk "$@"\n' > /usr/sbin/asterisk \
    && chmod 755 /usr/sbin/asterisk /opt/userio-migration-deps/asterisk-libs \
        /opt/userio-whatsapp-qr \
    && ln -sf /usr/local/bin/python3 /usr/bin/python3 \
    && ln -s /usr/local /opt/universal-userio/.venv
RUN mkdir -p /home/roomhacker/.cargo/bin \
    && ln -s /opt/userio-migration-deps/himalaya /home/roomhacker/.cargo/bin/himalaya \
    && chmod 755 /usr/local/bin/universal-userio-gmail-password /opt/userio-dion-call-helper
STOPSIGNAL SIGTERM
CMD ["python", "-m", "universal_userio.container_runtime"]

FROM backend AS voice
# Build-time package fetches (pip → download.pytorch.org / download-r2.pytorch.org)
# break on some hosts: server-100 2026-11-01 — TLS dies when ClientHello exceeds
# the path's effective MSS (~1400 B), which modern OpenSSL clienthellos hit.
# The autoupdate procedure passes PIP_PROXY (the host LAN proxy) to route pip
# traffic; empty default keeps CI and other hosts unchanged.
#
# This stays an ARG and is never promoted to ENV: a build arg that becomes an
# image ENV changes the container's Env list, and the voice swap procedure
# refuses a replacement whose environment differs from the running one.
ARG PIP_PROXY=""
RUN apt-get update && apt-get install -y --no-install-recommends espeak ffmpeg sudo \
    && apt-get clean \
    && groupadd -g 163 asterisk \
    && groupadd -g 994 notification-center && useradd -u 995 -g 994 -M notification-center \
    && python -m venv /opt/voice-legacy-sdk \
    && python -m venv --system-site-packages /opt/tts \
    && python -m venv --system-site-packages /opt/universal-userio/telegram-call-runtime
COPY deploy/containers/requirements-voice.txt /tmp/userio-voice-requirements.txt
RUN if [ -n "$PIP_PROXY" ]; then export https_proxy="$PIP_PROXY" http_proxy="$PIP_PROXY"; fi; \
    /opt/voice-legacy-sdk/bin/pip install --no-cache-dir -r /tmp/userio-voice-requirements.txt \
    && /opt/tts/bin/pip install --no-cache-dir numpy==2.2.6 omegaconf==2.3.1 \
    && /opt/tts/bin/pip install --no-cache-dir torch==2.14.0+cpu --index-url https://download.pytorch.org/whl/cpu \
    && /opt/universal-userio/telegram-call-runtime/bin/pip install --no-cache-dir ntgcalls==3.0.6 \
    && mkdir -p /home/roomhacker/.local/bin /home/roomhacker/.local/share/uv/tools/fast-agent-mcp/bin \
    && ln -s /usr/local/bin/fast-agent /home/roomhacker/.local/bin/fast-agent \
    && ln -s /opt/voice-legacy-sdk/bin/python /home/roomhacker/.local/share/uv/tools/fast-agent-mcp/bin/python
RUN printf '#!/bin/sh\nexec python -m universal_userio.container_platform lease "$@"\n' > /usr/local/bin/s21-lease \
    && printf '#!/bin/sh\nexec python -m universal_userio.container_platform submit "$@"\n' > /usr/local/bin/systemctl \
    && chmod 755 /usr/local/bin/s21-lease /usr/local/bin/systemctl
CMD ["python", "-m", "universal_userio.container_runtime", "--config", "/etc/userio-containers/voice.json"]

FROM nginx:stable-alpine AS frontend
RUN sed -i 's/worker_processes  auto;/worker_processes  1;/' /etc/nginx/nginx.conf
COPY src/universal_userio/static /usr/share/nginx/html
COPY deploy/containers/frontend.conf /etc/nginx/conf.d/default.conf
# A build run under a private umask leaves 0700 directories; nginx runs as
# uid 101 and would 404 every asset. Serve the tree, never execute it.
RUN chmod -R a=rX /usr/share/nginx/html

# Portable UserIO Voice: external STT/TTS/SDK endpoints, no host code mounts.
FROM python:3.12-slim-trixie AS portable-voice
ENV PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=/usr/local/lib/agentcall:/opt/universal-userio/src
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg espeak ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 163 asterisk && groupadd -g 994 notification-center \
    && useradd -u 1000 -m roomhacker
WORKDIR /opt/universal-userio
COPY deploy/containers/requirements.txt deploy/containers/requirements-portable-voice.txt /tmp/
RUN sed -i 's/^matrix-nio\[e2e\]==/matrix-nio==/' /tmp/requirements.txt \
    && pip install --no-cache-dir -r /tmp/requirements-portable-voice.txt
RUN pip freeze > /opt/userio-voice-dependencies.txt
ARG USERIO_REVISION
LABEL com.userio.portable-voice="1" org.opencontainers.image.revision=$USERIO_REVISION
COPY pyproject.toml setup.cfg MANIFEST.in /opt/universal-userio/
COPY src /opt/universal-userio/src
COPY scripts /opt/universal-userio/scripts
COPY --from=native-core-wheel /out/userio-wheel/ /tmp/userio-wheel/
RUN pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl \
    && rm -rf /tmp/userio-wheel \
    && python -I /opt/universal-userio/scripts/check_installed_native_core.py
COPY --from=asterisk-client /out/ /opt/userio-migration-deps/
# Optional external Secretary adapter; a public clone builds without it.
COPY deploy/containers/external/ /usr/local/lib/agentcall/
RUN printf '#!/bin/sh\nLD_LIBRARY_PATH=/opt/userio-migration-deps/asterisk-libs exec /opt/userio-migration-deps/asterisk "$@"\n' > /usr/sbin/asterisk \
    && chmod 755 /usr/sbin/asterisk /opt/userio-migration-deps/asterisk \
    && /usr/sbin/asterisk -V \
    && ln -s /usr/local /opt/universal-userio/.venv \
    && ln -s /usr/local /opt/universal-userio/telegram-call-runtime \
    && find /opt/universal-userio/src/universal_userio/voice -maxdepth 1 -name '*.py' \
        -exec ln -s '{}' /usr/local/lib/agentcall/ \; \
    && python -c 'import aiohttp,websockets,pydantic; from livekit import rtc; import agentcall_realtime_bridge' \
    && /opt/universal-userio/.venv/bin/python -c 'from livekit import rtc; from fast_agent.core.fastagent import FastAgent' \
    && /opt/universal-userio/telegram-call-runtime/bin/python -c 'from ntgcalls import NTgCalls; import universal_userio.telegram_call_worker' \
    && pip check
# The release context is authoritative for the image identity. A public clone
# has none, so the image describes the modules it carries.
COPY deploy/containers/portable-release.jso[n] /opt/universal-userio/.userio-portable-release.json
RUN USERIO_REVISION="$USERIO_REVISION" python /opt/universal-userio/scripts/voice_container.py describe \
    && python /opt/universal-userio/scripts/voice_container.py payload
ENTRYPOINT ["python", "/opt/universal-userio/scripts/voice_container.py"]
CMD ["serve"]
