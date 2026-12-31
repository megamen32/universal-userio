# Build the same locked ABI3 wheel used by the public package.
FROM rust:1.95-trixie AS voice-wheel
RUN apt-get update && apt-get install -y --no-install-recommends python3 python3-venv ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY pyproject.toml setup.cfg MANIFEST.in LICENSE /build/
COPY rust/userio-core rust/userio-core
COPY rust/userio-core-python rust/userio-core-python
COPY src src
RUN python3 -m venv /tmp/wheel-venv \
    && PYO3_BUILD_EXTENSION_MODULE=1 /tmp/wheel-venv/bin/python -m pip wheel --no-deps --wheel-dir /out .

FROM python:3.12.16-slim-trixie
ENV PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1
COPY deploy/containers/requirements.txt /tmp/requirements.txt
COPY tests/manual/isolated_matrix_media/constraints.py /tmp/qa_constraints.py
RUN python /tmp/qa_constraints.py /tmp/requirements.txt /tmp/constraints.txt \
    && pip install --no-cache-dir -c /tmp/constraints.txt \
    livekit==1.1.20 aiohttp==3.14.4 websockets==15.0.1 pydantic==2.13.5 \
    cryptography==50.0.2 regex==2026.9.29 numpy==2.5.4 \
    && pip check
COPY --from=voice-wheel /out /tmp/voice-wheel
RUN pip install --no-deps --no-cache-dir /tmp/voice-wheel/*.whl && rm -rf /tmp/voice-wheel
COPY tests/manual/isolated_matrix_media /opt/qa
RUN python -c 'from livekit import rtc; from _userio_core import voice_resample_pcm16; import universal_userio.matrix_call_worker, universal_userio.mcp_dispatch; from universal_userio.voice import agentcall_realtime_bridge'
USER 10001:10001
CMD ["python", "/opt/qa/run.py"]
