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

```sh
python -m pip install 'universal-userio[fast-agent] @ git+https://github.com/megamen32/universal-userio.git'
```

Или соберите образ сервера из своей копии, приватный доступ не нужен:

```sh
git clone https://github.com/megamen32/universal-userio.git && cd universal-userio
docker build --target backend -t universal-userio .
```

[Как запустить](docs/guide/self-host.md). UserIO распространяется по [лицензии MIT](LICENSE).

## Первый запуск

Для [своего сервера](docs/guide/self-host.md) нужны виртуальное окружение Python 3.12+ и Git. В [облачной версии](https://msg.bezrabotnyi.com/) установка не нужна. [Подключите канал](docs/guide/channels.md) и [авторизуйте MCP-клиент](docs/guide/connect-ai.md) через OAuth. Адрес облачной версии: `https://msg.bezrabotnyi.com/mcp`.

Вызовите `userio.channels.search` с `{"query":"agreement"}`. В `structuredContent.results` сверьте `match_body` и откройте `deep_link`, если ссылка есть.

[Все инструкции](docs/README.md) · [Поиск в истории](docs/history-search.md) · [Связь с Notice Place](docs/COMMUNICATIONS-ARCHITECTURE.md)
