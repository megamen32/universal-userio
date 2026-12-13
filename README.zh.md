# UserIO

[English](README.md) · [Русский](README.ru.md)

跨已连接的会话查找约定，打开原始消息后再起草回复。可访问的内容取决于已连接的账号及其权限。

```mermaid
flowchart LR
  A["已连接账号"] --> B["UserIO 搜索"] --> C["原始消息"]
```

## 安装

```sh
python -m pip install 'universal-userio[fast-agent] @ git+https://github.com/megamen32/universal-userio.git'
```

## 首次使用

[自行部署](docs/guide/self-host.md)需要 Python 3.12+ 虚拟环境和 Git。使用[托管版](https://msg.bezrabotnyi.com/)可跳过安装。[连接渠道](docs/guide/channels.md)，再通过 OAuth [授权 MCP 客户端](docs/guide/connect-ai.md)。托管版地址为 `https://msg.bezrabotnyi.com/mcp`。

用 `{"query":"agreement"}` 调用 `userio.channels.search`。在 `structuredContent.results` 中核对 `match_body`，如果有 `deep_link`，请打开它。

[全部指南](docs/README.md) · [历史搜索](docs/history-search.md) · [与 Notice Place 的分工](docs/COMMUNICATIONS-ARCHITECTURE.md)
