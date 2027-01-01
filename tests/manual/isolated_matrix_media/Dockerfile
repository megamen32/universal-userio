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
COPY tests/manual/isolated_matrix_media /opt/qa
# Install the exact production wheel supplied by build_image.sh.
COPY --from=qa-native-wheel / /tmp/userio-wheel/
RUN pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl && rm -rf /tmp/userio-wheel
COPY scripts/check_installed_native_core.py /opt/qa/check_installed_native_core.py
RUN python -I /opt/qa/check_installed_native_core.py
RUN python -c 'from livekit import rtc; from _userio_core import voice_pcm16_levels, voice_resample_pcm16; assert callable(voice_pcm16_levels) and callable(voice_resample_pcm16); import universal_userio.matrix_call_worker, universal_userio.mcp_dispatch; from universal_userio.voice import agentcall_realtime_bridge'
USER 10001:10001
RUN python -c 'from universal_userio.rust_core_binding import configured_read_evaluator; assert callable(configured_read_evaluator())'
CMD ["python", "/opt/qa/run.py"]
