FROM python:3.12.16-slim-trixie
ENV PYTHONPATH=/opt/userio/src PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1
COPY deploy/containers/requirements.txt /tmp/constraints.txt
RUN pip install --no-cache-dir -c /tmp/constraints.txt \
    livekit==1.1.20 aiohttp==3.14.4 websockets==15.0.1 pydantic==2.13.5 \
    cryptography==50.0.2 regex==2026.9.29 numpy==2.5.4 \
    && pip check
COPY src /opt/userio/src
COPY tests/manual/isolated_matrix_media /opt/qa
RUN python -c 'from livekit import rtc; import universal_userio.matrix_call_worker, universal_userio.mcp_dispatch; from universal_userio.voice import agentcall_realtime_bridge'
USER 10001:10001
CMD ["python", "/opt/qa/run.py"]
