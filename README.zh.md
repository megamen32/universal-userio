# UserIO

[English](README.md) · [Русский](README.ru.md)

跨已连接的会话查找约定，打开原始消息后再起草回复。可访问的内容取决于已连接的账号及其权限。

```mermaid
flowchart LR
  A["已连接账号"] --> B["UserIO 搜索"] --> C["原始消息"]
```

**目标架构：** 在现有的统一 HTTP/JSON 连接器接口上使用同一个可复用的
MCP 外观，可以配置一个或多个提供商。不同提供商支持的操作可以不同，权限按
账号验证，原始请求标识与结果回读保持一致。[架构约定](docs/COMMUNICATIONS-ARCHITECTURE.md#one-reusable-mcp-facade-target)
说明目标设计，并不表示所有独立配置均已部署。

## 安装

在已安装 Git、Rust/Cargo 1.95+ 和本地链接器的 Python 3.12+ 虚拟环境中，一条命令即可构建并安装 Python 服务及其必需的 Rust ABI3 核心。构建使用已提交的 Cargo.lock；失败时不会改为安装纯 Python 核心。

```sh
python -m pip install 'universal-userio[fast-agent] @ git+https://github.com/megamen32/universal-userio.git'
```

容器部署使用同一个 wheel 构建路径。普通后端不需要语音角色；音频和通话是可选功能。

## 首次使用

[自行部署](docs/guide/self-host.md)需要上述工具。使用[托管版](https://msg.bezrabotnyi.com/)可跳过安装。[连接渠道](docs/guide/channels.md)，再通过 OAuth [授权 MCP 客户端](docs/guide/connect-ai.md)。托管版地址为 `https://msg.bezrabotnyi.com/mcp`。

用 `{"query":"agreement"}` 调用 `userio.channels.search`。在 `structuredContent.results` 中核对 `match_body`，如果有 `deep_link`，请打开它。

[全部指南](docs/README.md) · [历史搜索](docs/history-search.md) · [与 Notice Place 的分工](docs/COMMUNICATIONS-ARCHITECTURE.md)
