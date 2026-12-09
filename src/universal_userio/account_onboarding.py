"""Credential-free links to the existing account onboarding pages.

This is MCP transport glue: provider authorization stays in the existing web
flows and account-scoped connectors. Opening or previewing a returned link does
not start a Telegram login or replace an existing session.
"""
from __future__ import annotations

from typing import Any
from urllib.parse import urlencode


ACCOUNT_ADD_PROVIDERS = (
    "telegram", "whatsapp", "max", "vk", "vk-personal", "vk-community",
    "gmail", "yandex", "mail", "email", "imap", "matrix", "sms", "phone",
    "calls", "dion", "chatgpt",
)
_ALIASES = {"vk": "vk-personal", "mail": "imap", "email": "imap", "phone": "calls"}


def account_add_link(arguments: dict[str, Any], *, username: str) -> dict[str, Any]:
    """Return a stable link, leaving all credentials and confirmation in the browser."""
    from .search import PUBLIC_WEB_URL

    if set(arguments) - {"provider"}:
        raise ValueError("unexpected_account_add_arguments")
    provider = arguments.get("provider")
    if "provider" in arguments:
        if not isinstance(provider, str) or provider not in ACCOUNT_ADD_PROVIDERS:
            raise ValueError("unsupported_provider")
        provider = _ALIASES.get(provider, provider)
    if provider == "telegram":
        path = "/telegram-qr/"
    elif provider == "chatgpt":
        path = "/connect-mcp"
    elif provider:
        path = "/accounts/connect/new?" + urlencode({"service": provider})
    else:
        path = "/accounts/connect/new"
    base = PUBLIC_WEB_URL.rstrip("/")
    instructions = (
        "Откройте ссылку и войдите в тот же профиль UserIO, который указан в userio_username. "
        "Подключение завершите на странице."
    )
    if provider == "telegram":
        instructions += (
            " Нажмите «Показать QR-код» или «Переподключить Telegram»."
            " QR-код обновляется автоматически; ссылка остаётся прежней."
            " Отсканируйте его в Telegram: Настройки → Устройства → Подключить устройство."
            " Код входа и облачный пароль вводите только на странице."
            " Для восстановления выберите тот же Telegram-аккаунт."
        )
    return {
        "ok": True,
        "status": "awaiting_user",
        "provider": provider,
        "userio_username": username,
        "login_url": base + "/login?" + urlencode({"next": path}),
        "connect_url": base + path,
        "instructions": instructions,
        "next_tool": "userio.accounts.list",
    }
