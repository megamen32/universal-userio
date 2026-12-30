# UserIO

[English](README.md) · [简体中文](README.zh.md)

Найдите договорённость в подключённых чатах и откройте исходное сообщение перед подготовкой ответа. Доступ зависит от подключённых аккаунтов и разрешений.

```mermaid
flowchart LR
  A["Подключённые аккаунты"] --> B["Поиск UserIO"] --> C["Исходное сообщение"]
```

**Целевая архитектура:** один переиспользуемый MCP-фасад поверх общего
HTTP/JSON-интерфейса, с конфигурацией одного или нескольких провайдеров.
Поддерживаемые операции могут различаться; права проверяются для конкретного
аккаунта, идентификатор исходного запроса и проверка результата общие.
[Архитектурный контракт](docs/COMMUNICATIONS-ARCHITECTURE.md#one-reusable-mcp-facade-target)
описывает направление разработки, а не готовность всех конфигураций.

## Установка

В виртуальном окружении Python 3.12+ с Git, Rust/Cargo 1.95+ и системным компоновщиком одна команда собирает и устанавливает обязательное Rust-ядро ABI3 вместе с Python-сервисом. Сборка использует зафиксированный Cargo.lock; при ошибке установка не подменяет ядро Python-версией.

```sh
python -m pip install 'universal-userio[fast-agent] @ git+https://github.com/megamen32/universal-userio.git'
```

Для контейнерного развёртывания тот же wheel собирается в образе сервера из публичной копии:

```sh
git clone https://github.com/megamen32/universal-userio.git && cd universal-userio
docker build --target backend -t universal-userio .
```

Обычному backend не нужна голосовая роль; аудио и звонки подключаются по желанию. [Как запустить](docs/guide/self-host.md). UserIO распространяется по [лицензии MIT](LICENSE).

## Первый запуск

Для [своего сервера](docs/guide/self-host.md) нужны инструменты, указанные выше. В [облачной версии](https://msg.bezrabotnyi.com/) установка не нужна. [Подключите канал](docs/guide/channels.md) и [авторизуйте MCP-клиент](docs/guide/connect-ai.md) через OAuth. Адрес облачной версии: `https://msg.bezrabotnyi.com/mcp`.

Вызовите `userio.channels.search` с `{"query":"agreement"}`. В `structuredContent.results` сверьте `match_body` и откройте `deep_link`, если ссылка есть.

[Все инструкции](docs/README.md) · [Поиск в истории](docs/history-search.md) · [Связь с Notice Place](docs/COMMUNICATIONS-ARCHITECTURE.md)
