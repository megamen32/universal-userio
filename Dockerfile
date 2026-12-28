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

FROM rust:1.95-trixie AS archive-intake-build
WORKDIR /build
COPY tools/userio-archive-intake /build
RUN cargo build --release --locked

FROM python:3.12-slim-trixie AS backend
ENV PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 \
    PYTHONPATH=/opt/universal-userio/src \
    OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
RUN apt-get update && apt-get install -y --no-install-recommends \
    age ca-certificates openssh-client util-linux git libatomic1 libstdc++6 \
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
COPY deploy/containers/requirements.txt /tmp/userio-requirements.txt
RUN pip install --no-cache-dir -r /tmp/userio-requirements.txt
# Release contexts may be extracted under umask 077. Set program modes on
# copy so uid 1000 can load code without copying up installed node_modules.
COPY --chmod=0644 deploy/whatsapp-qr-connector/package*.json /opt/userio-whatsapp-qr/
RUN cd /opt/userio-whatsapp-qr && npm ci --omit=dev --no-audit --no-fund \
    && mkdir -p /opt/userio-matrix-bridge /run/userio /opt/userio-migration-deps
COPY --chmod=0644 pyproject.toml /opt/universal-userio/
COPY --chmod=u=rwX,go=rX src /opt/universal-userio/src
COPY --chmod=u=rwX,go=rX deploy/whatsapp-qr-connector /opt/userio-whatsapp-qr
COPY --chmod=0644 deploy/matrix-provider-bridge/bridge.py /opt/userio-matrix-bridge/bridge.py
COPY --chmod=0755 deploy/containers/external/asterisk deploy/containers/external/himalaya /opt/userio-migration-deps/
COPY --chmod=0644 deploy/containers/external/himalaya-licenses/* /opt/userio-migration-deps/himalaya-licenses/
COPY --chmod=0644 deploy/containers/external/asterisk-libs/*.so* /opt/userio-migration-deps/asterisk-libs/
COPY --chmod=0644 deploy/containers/external/userio_hermes_dispatcher.py /opt/userio-migration-deps/
COPY --chmod=0644 deploy/containers/release.json /opt/universal-userio/.userio-release.json
COPY deploy/universal-userio-gmail-password /usr/local/bin/universal-userio-gmail-password
RUN printf '#!/bin/sh\nLD_LIBRARY_PATH=/opt/userio-migration-deps/asterisk-libs exec /opt/userio-migration-deps/asterisk "$@"\n' > /usr/sbin/asterisk \
    && chmod 755 /usr/sbin/asterisk /opt/userio-migration-deps/asterisk-libs \
        /opt/userio-whatsapp-qr \
    && ln -sf /usr/local/bin/python3 /usr/bin/python3 \
    && ln -s /usr/local /opt/universal-userio/.venv
RUN pip install --no-deps --no-cache-dir . \
    && mkdir -p /home/roomhacker/.cargo/bin \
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

# Public portable voice core: tracked engine and public dependencies; not a deployable voice image.
FROM python:3.12-slim AS portable-voice-core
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
LABEL com.userio.portable-voice-core="1" org.opencontainers.image.revision=$USERIO_REVISION
COPY pyproject.toml /opt/universal-userio/
COPY src /opt/universal-userio/src
COPY scripts /opt/universal-userio/scripts
RUN pip install --no-deps --no-cache-dir . \
    && ln -s /usr/local /opt/universal-userio/.venv \
    && mkdir -p /usr/local/lib/agentcall \
    && find /opt/universal-userio/src/universal_userio/voice -maxdepth 1 -name '*.py' \
        -exec ln -s '{}' /usr/local/lib/agentcall/ \; \
    && python -c 'import aiohttp,websockets,pydantic; from livekit import rtc; import agentcall_realtime_bridge' \
    && /opt/universal-userio/.venv/bin/python -c 'from livekit import rtc; from fast_agent.core.fastagent import FastAgent' \
    && pip check

# Private assembly: explicit, verified external adapter/PBX inputs and release manifest.
FROM portable-voice-core AS portable-voice
LABEL com.userio.portable-voice="1"
COPY deploy/containers/external/agentcall_secretary_voice.py /usr/local/lib/agentcall/agentcall_secretary_voice.py
COPY deploy/containers/external/asterisk /opt/userio-migration-deps/asterisk
COPY deploy/containers/external/asterisk-libs /opt/userio-migration-deps/asterisk-libs
RUN printf '#!/bin/sh\nLD_LIBRARY_PATH=/opt/userio-migration-deps/asterisk-libs exec /opt/userio-migration-deps/asterisk "$@"\n' > /usr/sbin/asterisk \
    && chmod 755 /usr/sbin/asterisk /opt/userio-migration-deps/asterisk \
    && /usr/sbin/asterisk -V \
    && python -c 'import agentcall_secretary_voice'
# The release context is authoritative for the installed image identity.
COPY deploy/containers/portable-release.json /opt/universal-userio/.userio-portable-release.json
ENTRYPOINT ["python", "/opt/universal-userio/scripts/voice_container.py"]
CMD ["serve"]

# Reuse the verified portable runtime; only controller and published SDK adapter change.
FROM ghcr.io/megamen32/universal-userio-voice@sha256:4c280012e94f4a19beea807cb056436053941e4ab1951266473d3ab3ef2dafcc AS portable-voice-controller
ARG USERIO_REVISION
LABEL org.opencontainers.image.revision=$USERIO_REVISION
COPY scripts /opt/universal-userio/scripts
COPY deploy/containers/external/agentcall_secretary_voice.py /usr/local/lib/agentcall/agentcall_secretary_voice.py
COPY deploy/containers/portable-release.json /opt/universal-userio/.userio-portable-release.json
RUN python /opt/universal-userio/scripts/voice_container.py payload

# Reuse the currently installed portable runtime and its verified SDK adapter.
# Only the durable transcription submission and its supervisor change.
FROM ghcr.io/megamen32/universal-userio-voice@sha256:a008585bdb32e626db5779ed8e820f0e59424057c1be96733ebdba3145f28e93 AS portable-voice-transcription
ARG USERIO_REVISION
LABEL org.opencontainers.image.revision=$USERIO_REVISION
COPY scripts/voice_container.py /opt/universal-userio/scripts/voice_container.py
COPY src/universal_userio/voice/agentcall_recording_transcribe.py /opt/universal-userio/src/universal_userio/voice/agentcall_recording_transcribe.py
COPY src/universal_userio/voice/agentcall_realtime_bridge.py src/universal_userio/voice/stt_provider.py /opt/universal-userio/src/universal_userio/voice/
COPY deploy/containers/portable-release.json /opt/universal-userio/.userio-portable-release.json
RUN python /opt/universal-userio/scripts/voice_container.py payload

# Incoming host Answer/AudioSocket contract fix; reuse verified dependencies and SDK adapter.
FROM ghcr.io/megamen32/universal-userio-voice@sha256:cdea3f878124267aed2fce266a48f6a09fbbf366794fbcdb4d8219dbd16e9317 AS portable-voice-socket
ARG USERIO_REVISION
LABEL org.opencontainers.image.revision=$USERIO_REVISION
COPY src/universal_userio/voice/agentcall_realtime_bridge.py /opt/universal-userio/src/universal_userio/voice/agentcall_realtime_bridge.py
COPY src/universal_userio/voice/agentcall_recording_transcribe.py src/universal_userio/voice/stt_provider.py /opt/universal-userio/src/universal_userio/voice/
COPY scripts/voice_container.py /opt/universal-userio/scripts/voice_container.py
COPY deploy/containers/portable-release.json /opt/universal-userio/.userio-portable-release.json
RUN python /opt/universal-userio/scripts/voice_container.py payload
