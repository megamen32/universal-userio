"""Shared private AgentCall bridge components.

The public/native launcher imports compatibility names from ``api``. The
listener/controller and transport modules own I/O and admission; ``session``
and ``dialogue`` consume one admitted call. AudioSocket, capture/VAD, playback,
speech adapters and recording share one media path. ``pcm`` calls the installed
Rust ABI3 core for resampling and levels; there is no second runtime kernel.

Deployment-specific endpoints, account settings and credentials are external.
In particular, configure ``AGENTCALL_LLM_URL`` in the deployment when using
the plain dialogue model; there is no private-host fallback.
"""
