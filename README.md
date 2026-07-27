# codebase-memory-mcp (Rust port)

codebase-memory-mcp 的 Rust 重写版，后端 Rust + 前端 React（graph-ui）。
与 C 版 MCP 协议字节级兼容，`testhub_platform_cnb` 切换两个版本几乎无感。

## 目录结构

```
codebase-memory-mcp-rust-zcode/
├── Cargo.toml              # 工作区 + 根 crate
├── crates/
│   ├── cbm-core/           # 平台、项目名派生、SQLite 图存储
│   ├── cbm-pipeline/       # 文件发现、tree-sitter 索引、提取
│   ├── cbm-mcp/            # MCP JSON-RPC 服务器 + 15 个工具
│   ├── cbm-http/           # HTTP UI 服务器（端口 9749）
│   └── cbm-cli/            # CLI 子命令
├── src/main.rs             # 入口：MCP stdio / HTTP UI / CLI
├── src/logging.rs          # 日志初始化（文件滚动 + 控制台双写）
├── graph-ui/               # React + Three.js 前端（Vite）
├── logs/                   # 运行时日志（按天滚动，已 gitignore）
└── tests/                  # 集成测试
```

## 启动方式

### 第一步：构建并启动 Rust 后端

```bash
cd /d/development/workplace_20260719/codebase-memory-mcp-rust-zcode

# 构建（首次需要编译依赖，后续增量构建很快）
cargo build

# 以 UI 模式启动（默认端口 9749）
cargo run -- --ui=true
```

后台会在终端输出（`--console-log=on` 时）：
```
2026-07-26T11:55:46Z  INFO codebase_memory_mcp: starting HTTP UI server on port 9749
2026-07-26T11:55:46Z  INFO cbm_http: codebase-memory-mcp UI server listening on http://127.0.0.1:9749
2026-07-26T11:55:46Z  INFO cbm_http: API docs (Scalar) available at http://127.0.0.1:9749/apidocs
```

### 第二步：安装前端依赖并启动开发服务器

**新开一个终端**（CMD/PowerShell/Git Bash 均可）：

```bash
cd /d/development/workplace_20260719/codebase-memory-mcp-rust-zcode/graph-ui

# 安装依赖（首次运行，只需要做一次）
npm install

# 启动 Vite 开发服务器
npm run dev
```

前端开发服务器会在终端输出：
```
VITE v6.4.3  ready in xxx ms
  ➜  Local:   http://localhost:5173/
```

### 第三步：打开浏览器

访问 **http://localhost:5173**，前端会自动连接后端的 `/rpc` 和 `/api` 接口。

## 工作原理

```
浏览器 (localhost:5173)
  │
  ▼
Vite 开发服务器 ─── 代理 /rpc → http://127.0.0.1:9749/rpc
  │                  代理 /api → http://127.0.0.1:9749/api
  ▼
Rust 后端 (端口 9749) ←── 索引、搜索、图查询
```

前端（graph-ui）通过 Vite 配置的代理规则将 `/rpc` 和 `/api` 请求转发到 Rust 后端的 9749 端口。
这和原 C 构建的架构完全一致，因此前端代码无需任何修改。

## 运行模式

| 命令 | 模式 | 用途 |
|------|------|------|
| `cargo run` | MCP stdio 服务器 | 标准 MCP 协议，供 MCP 客户端连接（默认模式） |
| `cargo run -- --ui=true` | HTTP 服务器 | 前端图可视化 + RESTful 工具调用（端口 9749） |
| `cargo run -- --ui=true --port=8080` | HTTP 服务器 | 自定义端口 |
| `cargo run -- --ui=true --console-log=off` | HTTP 服务器 | 关闭控制台日志，仅写日志文件 |
| `codebase-memory-mcp cli <tool> --args-file <tmp>` | CLI 一次性调用 | 脚本/子进程方式调单个工具 |

> 三种模式按需选择：标准 MCP 客户端走 **MCP stdio**；脚本/其他服务走 **HTTP**（`/api/tools/call`）；shell 走 **CLI**。

## HTTP 工具调用（RESTful）

`--ui=true` 启动的 HTTP 服务器除了图可视化和 JSON-RPC `/rpc`，还提供更简洁的 RESTful 工具调用接口，调用方无需构造 JSON-RPC 信封，直接发 JSON 请求拿 JSON 响应：

**列出所有可用工具：**
```bash
curl http://127.0.0.1:9749/api/tools
```

**调用单个工具：**
```bash
curl -X POST http://127.0.0.1:9749/api/tools/call \
  -H "Content-Type: application/json" \
  -d '{"tool":"search_graph","args":{"project":"<项目名>","name_pattern":"main","limit":5,"format":"json"}}'
```

请求体字段：
- `tool`（必填）：工具名，如 `search_graph` / `get_code_snippet` / `trace_path` / `list_projects`，完整列表见 `GET /api/tools`
- `args`（可选）：工具参数对象。查询类工具一般需 `project`，建议传 `format=json` 拿结构化结果

响应体：
```json
{
  "isError": false,
  "result": { ... },          // 工具 text 若为合法 JSON 则解析后返回对象，否则返回字符串
  "structuredContent": { ... }
}
```

接口同样在 `/apidocs` 的 Scalar 文档里可见、可在线试调（tag 为 `tools`）。


## 日志

后端基于 `tracing` 实现日志，**始终写入文件**，**控制台输出可由启动参数控制**。

- **文件日志**：始终写入 `logs/cbm.log.YYYY-MM-DD`，按天滚动（自动按日期切分，无需手动清理）。
- **控制台日志**：默认输出到 stdout，可通过 `--console-log=on|off` 开关。
- **日志级别**：默认 `info`，可通过环境变量 `RUST_LOG` 调整（如 `RUST_LOG=debug`）。

```bash
# 默认：控制台 + 文件双写
cargo run -- --ui=true

# 关闭控制台输出，仅写日志文件（适合后台服务 / 守护进程）
cargo run -- --ui=true --console-log=off

# 调整日志级别为 debug
RUST_LOG=debug cargo run -- --ui=true
```

无论哪种运行模式（MCP stdio / HTTP UI / CLI），启动时都会初始化日志，因此 `logs/` 下都会有记录。

## API 文档

HTTP UI 模式下，后端通过 [Scalar](https://github.com/scalar/scalar) 提供交互式 API 文档（类似 Swagger UI，可直接在页面里试调接口）。

启动 UI 模式后，浏览器访问：

```
http://127.0.0.1:9749/apidocs      # 端口随 --port 参数变化
```

文档涵盖后端对外暴露的全部接口，按 tag 分组：

| 接口 | 方法 | 说明 |
|------|------|------|
| `/rpc` | POST | JSON-RPC 工具调用入口（`tools/list`、`tools/call`） |
| `/api/projects` | GET | 列出所有已索引的项目 |
| `/api/layout` | GET | 获取图谱 3D 布局数据（节点 + 边） |
| `/api/repo-info` | GET | 获取仓库元数据（根路径、分支等） |

OpenAPI 规范由 `utoipa` 在编译期从 `#[utoipa::path]` 注解生成，并内联在 `/apidocs` 页面中，无需额外维护文档。在 Scalar 页面里可以直接填参数、点发送，对接口进行在线调试。



## MCP 服务器（testhub 集成模式）

```bash
# 直接启动 MCP stdio 服务器（无参数）
cargo run
```

testhub 的 `MCPServerConfig` 配置：
```json
{
  "name": "codebase_memory",
  "transport_type": "stdio",
  "config_json": { "command": "<path-to>/codebase-memory-mcp.exe", "args": [] },
  "enabled": true,
  "description": "代码知识图谱（Rust 版）"
}
```

## 测试

```bash
cargo test
```

## 与 C 版的主要差异

| 维度 | C 版 | Rust 版 |
|------|------|---------|
| 语义搜索（semantic_query） | 编译进 nomic-embed 模型 | 返回空结果 + 提示 |
| Cypher 查询（query_graph） | 自研 Cypher 引擎 | 返回"未实现"提示 |
| daemon / watcher / 版本 cohort | 全功能 | 单进程，不做跨进程协调 |
| 43 个 agent 安装器 | 全支持 | 暂未实现 |
| tree-sitter 索引 | 158 种语言 | 11 种语言（Python/JS/TS/TSX/Go/Java/C/C++/C#/Rust） |
| 15 个 MCP 工具 | ✅ | ✅（字节级兼容） |
| SQLite 图存储 | ✅ | ✅（相同 schema） |
| React 前端 | ✅（graph-ui） | ✅（复用 graph-ui 源码） |

## 构建产物

```bash
# 调试构建
cargo build

# 发布构建（二进制大小优化）
cargo build --release
```

产物位于 `target/debug/codebase-memory-mcp.exe` 或 `target/release/codebase-memory-mcp.exe`。
