# UserIO

[Русский](README.ru.md) · [简体中文](README.zh.md)

Find an agreement across connected conversations and open the original message before drafting a reply. Access depends on the accounts and permissions you connect.

```mermaid
flowchart LR
  A["Connected accounts"] --> B["UserIO search"] --> C["Source message"]
```

**Architecture direction:** a single reusable MCP facade over the common
HTTP/JSON connector interface, configured for one or multiple providers.
Their supported operations may differ; access remains per authorized
account and the original request/readback identity remains unchanged.
See the [target architecture](docs/COMMUNICATIONS-ARCHITECTURE.md#one-reusable-mcp-facade-target);
this is not a claim that every standalone provider configuration is installed.

## Install

```sh
python -m pip install 'universal-userio[fast-agent] @ git+https://github.com/megamen32/universal-userio.git'
```

Or build the server image from a clone, without any private access:

```sh
git clone https://github.com/megamen32/universal-userio.git && cd universal-userio
docker build --target backend -t universal-userio .
```

[Run it](docs/guide/self-host.md). UserIO is released under the [MIT license](LICENSE).

## First use

Use a Python 3.12+ virtual environment and Git for [self-hosting](docs/guide/self-host.md). For [hosted UserIO](https://msg.bezrabotnyi.com/), skip installation. [Connect a channel](docs/guide/channels.md) and [authorize your MCP client](docs/guide/connect-ai.md) with OAuth at `https://msg.bezrabotnyi.com/mcp` on the hosted service.

Call `userio.channels.search` with `{"query":"agreement"}`. Inspect `structuredContent.results`. Check `match_body` and open `deep_link` when present.

[All guides](docs/README.md) · [History search](docs/history-search.md) · [How UserIO and Notice Place work together](docs/COMMUNICATIONS-ARCHITECTURE.md)
