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


## 部门化访问控制（access_key）

知识图谱按**部门（租户）**隔离：每个项目必须绑定到一个部门，所有数据工具调用必须携带该部门签发的 `access_key`（`cbm_` 前缀），否则返回 `unauthorized`。密钥只存 SHA-256 哈希，明文在创建/重置时仅返回一次。

**数据落地**：部门/密钥/项目绑定持久化在关系数据库（经 `rust-database-compatible-access-sdk`，默认本地 SQLite `admin/cbm_admin.db`，位于图谱缓存目录下）。

### 环境变量

| 变量 | 默认 | 说明 |
|---|---|---|
| `CBM_DB_URL` | `sqlite://<cache>/admin/cbm_admin.db?mode=rwc` | 管理库（支持 mysql/postgres，如 `mysql://user:pwd@host/cbm`） |
| `CBM_AUTH_REQUIRED` | `true` | 是否强制鉴权（**默认强制**） |
| `CBM_ADMIN_API_KEY` | 未设置 | 管理操作密钥。HTTP 模式下未设置则 admin API 整体拒绝；stdio/CLI 调用方在未设置时按本地可信处理，设置后需在 `admin_key` 参数中携带 |
| `CBM_CACHE_DIR` | `~/.cache/codebase-memory-mcp` | 图谱缓存目录（admin 库默认放其 `admin/` 子目录） |

### 首次引导（bootstrap）

```bash
export CBM_ADMIN_API_KEY=your-admin-key
# 1) 启动服务（stdio 或 --ui=true 均可）
# 2) 创建部门（返回明文 access_key，仅此一次）
codebase-memory-mcp cli admin_create_department \
  --args-file <(echo '{"name":"平台研发部","admin_key":"your-admin-key"}')
# 3) 绑定项目到部门
codebase-memory-mcp cli admin_bind_project \
  --args-file <(echo '{"project":"<项目名>","department_id":1,"admin_key":"your-admin-key"}')
# 4) 客户端调用数据工具时携带 access_key
codebase-memory-mcp cli search_graph \
  --args-file <(echo '{"project":"<项目名>","query":"login","access_key":"<cbm_...>"}')
```

### MCP 工具

- 15 个数据工具的 inputSchema 均注入可选 `access_key` 属性（`tools/list` 可见）；
- 新增 7 个 admin 工具：`admin_create_department` / `admin_list_departments` / `admin_list_keys` / `admin_reset_key` / `admin_revoke_key` / `admin_bind_project` / `admin_list_projects`；
- 索引成功（`index_repository`）自动把项目绑定到调用方部门；`delete_project` 同步解除绑定；`list_projects` 只返回本部门项目。

### HTTP API

- 数据端点（`/rpc`、`/api/layout`、`/api/projects`、`/api/repo-info`、`/api/tools*`）从 `x-department-id` + `x-access-key` 请求头解析租户；无头且开启强制鉴权时返回 401；
- admin API（`/api/admin/departments` 及其 `/keys`、`/keys/reset`、`/keys/:kid/revoke`、`/api/admin/projects`、`PUT /api/admin/projects/:project`）要求 `x-admin-key` 且 `CBM_ADMIN_API_KEY` 已配置；
- graph-ui 新增 **Access** 页：连接设置（管理密钥/部门 access_key）、部门与密钥管理（创建/重置/吊销，明文密钥弹窗仅显示一次）、项目→部门绑定。

### 调用方适配（Breaking change）

`CBM_AUTH_REQUIRED` 默认 `true`：现有直接调用方（如 testhub 的 `cbm_code_tools.py` CLI 调用）需在工具参数中携带 `access_key`；`auto-sphere-agent-app` 已按部门自动携带（部门密钥经 `POST /v1/admin/departments/{id}/cbm-key` 配置）。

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

## Graph-UI 支持端点

graph-ui（Projects / Control 页）依赖的 `/api/*` 端点已全部由 Rust 后端实现（此前落入 fallback 返回 `endpoint not implemented`）：

| 端点 | 方法 | 说明 |
|---|---|---|
| `/api/project-health?name=` | GET | 项目健康点：`{status: healthy\|missing\|corrupt, nodes, edges, size_bytes}`（租户保护） |
| `/api/adr?project=` | GET | 读取 Architecture Decision Record（租户保护） |
| `/api/adr` | POST | 保存/删除 ADR（body `{project, content}`，空 content 删除；租户保护） |
| `/api/browse?path=` | GET | 目录浏览（索引对话框选路径用；Windows 枚举盘符） |
| `/api/index` | POST | 启动**后台**索引任务（body `{root_path, project_name?}`，数据工具：需 access_key 头） |
| `/api/index-status` | GET | 后台索引任务列表（`indexing`/`done`/`error`，UI 轮询） |
| `/api/project?name=` | DELETE | 删除项目（数据工具：需 access_key 头） |
| `/api/logs?lines=` | GET | 当日滚动日志 tail |
| `/api/processes` | GET | 进程总览（当前进程；CPU/RAM 为 0，待引入进程信息库后增强） |
| `/api/ui-config` | GET | UI 配置：`{lang, upstream_issues_url}`（语言按 Accept-Language 识别） |

> 数据类端点（project-health / adr / index / project DELETE）沿用部门鉴权：需 `x-department-id` + `x-access-key` 头（或 open 模式）；ADR 持久化于各项目图谱库新增的 `adr` 表（`CREATE TABLE IF NOT EXISTS`，存量库自动升级），MCP `manage_adr` 工具同步从 stub 改为真实读写。

## 登录态 · 个人知识图谱 · 密钥分享授权

登录用户可创建自己的知识图谱、签发访问密钥，并将密钥**分享授权**给部门 / 角色 / 个人。

### 模型

- **账号**：`users`（用户名+Argon2id 密码）+ `user_sessions`（`cbm_ut_` Bearer token，只存 SHA-256，30 天 TTL）。`POST /api/auth/login` → `{token, user, expires_in_days}`。
- **个人图谱**：登录用户经 `/api/index`（携带 `Authorization: Bearer`）索引本地目录，项目归属自己（`repositories.owner_user_id`）；`GET /api/my/projects` 查看。
- **个人密钥**：`POST /api/my/keys {project_ids}` 为我的项目签发密钥（明文仅返回一次）；`key_projects` 限定可访问项目。
- **分享授权**：`POST /api/my/keys/:id/grants {grant_type: department|role|user, target_id}` —— 将密钥授权给部门 / 角色（`roles` + `user_roles`，管理员维护）/ 个人；`DELETE .../grants/:gid` 撤销。
- **使用校验**（`resolve_presenter`）：个人密钥 → 必须登录且为 owner 或命中授权（user/role/department）；部门密钥（owner 为空，ASA/legacy）→ 维持原部门校验，**外部集成不受影响**。
- **创建与访问分离**：`access_key` 只控制**知识图谱的访问/检索**（读），不控制创建——`index_repository` 与 `/api/index` 是**开放**操作，无需密钥/登录即可创建图谱；带凭据时凭据仅用于归属（登录用户 → owner，部门密钥 → 部门绑定），未归属图谱可由管理员绑定部门或由登录用户重新索引认领。
- **管理**：`CBM_ADMIN_API_KEY` 继续管系统 —— `/api/admin/users`（建/删用户、分配角色）、`/api/admin/roles`（建/删角色）、部门与项目绑定（现状）；MCP 侧新增同名 admin 工具。
- **graph-ui Access 页**：登录/登出/改密、我的知识图谱与密钥（创建/绑定/授权/撤销/重置/吊销，授权对话框列出部门/角色/用户目录）、系统管理（用户/角色/部门/绑定）。
