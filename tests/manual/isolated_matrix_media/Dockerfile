# Same locked ABI3 wheel inputs as the canonical backend. The QA media caller
# constructs UserIOService, whose native-default registry must exist before a call.
FROM rust:1.95-trixie AS qa-core-wheel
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

FROM python:3.12.16-slim-trixie
ENV PYTHONPATH=/opt/userio/src PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1
COPY deploy/containers/requirements.txt /tmp/requirements.txt
COPY tests/manual/isolated_matrix_media/constraints.py /tmp/qa_constraints.py
RUN python /tmp/qa_constraints.py /tmp/requirements.txt /tmp/constraints.txt \
    && pip install --no-cache-dir -c /tmp/constraints.txt \
    livekit==1.1.20 aiohttp==3.14.4 websockets==15.0.1 pydantic==2.13.5 \
    cryptography==50.0.2 regex==2026.9.29 numpy==2.5.4 \
    && pip check
COPY src /opt/userio/src
COPY --from=qa-core-wheel /out/userio-wheel/ /tmp/userio-wheel/
RUN pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl && rm -rf /tmp/userio-wheel
COPY tests/manual/isolated_matrix_media /opt/qa
# Install the exact production wheel supplied by build_image.sh.
COPY --from=qa-native-wheel / /tmp/userio-wheel/
RUN pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl && rm -rf /tmp/userio-wheel
COPY scripts/check_installed_native_core.py /opt/qa/check_installed_native_core.py
RUN python -I /opt/qa/check_installed_native_core.py
RUN python -c 'from livekit import rtc; import universal_userio.matrix_call_worker, universal_userio.mcp_dispatch; from universal_userio.voice import agentcall_realtime_bridge'
USER 10001:10001
RUN python -c 'from universal_userio.rust_core_binding import configured_read_evaluator; assert callable(configured_read_evaluator())'
CMD ["python", "/opt/qa/run.py"]
