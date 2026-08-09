//! codebase-memory-mcp — Rust port entry point.
//!
//! Dispatches to:
//!   Default (no subcommand)  → MCP stdio server (testhub integration)
//!   --ui=true                → HTTP server (graph-ui at port 9749)
//!   cli <tool> [--flags]     → one-shot CLI mode
//!   install / uninstall / update / config → administration

mod logging;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let argc = args.len();

    // Parse global flags first.
    let mut ui_enabled = false;
    let mut ui_port: u16 = 9749;
    let mut console_log = true;
    let mut console_log_explicit = false;
    let mut explicit_cli = false;

    for i in 1..argc {
        match args[i].as_str() {
            "--version" => {
                println!("codebase-memory-mcp {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                help();
                return;
            }
            arg if arg.starts_with("--ui=") => {
                ui_enabled = &arg["--ui=".len()..] == "true";
            }
            arg if arg.starts_with("--port=") => {
                if let Ok(p) = arg["--port=".len()..].parse::<u16>() {
                    ui_port = p;
                }
            }
            arg if arg.starts_with("--console-log=") => {
                console_log = match &arg["--console-log=".len()..] {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    _ => true, // 未知值按默认开启处理
                };
                console_log_explicit = true;
            }
            "cli" => {
                explicit_cli = true;
            }
            "install" | "uninstall" | "update" | "config" => {
                // 子命令在日志初始化前，仍用 stderr 兜底（此时 logger 尚未建立）。
                eprintln!("codebase-memory-mcp: {} subcommand not yet implemented", args[i]);
                std::process::exit(1);
            }
            _ => {}
        }
    }

    // 默认 MCP stdio 模式（无 --ui 且非 cli）几乎总是被其他进程通过 subprocess 拉起，
    // 控制台输出（即使走 stderr）对调用方是干扰。故此模式下控制台默认关闭，
    // 除非显式 --console-log=on。日志始终写入文件。
    if !ui_enabled && !explicit_cli && !console_log_explicit {
        console_log = false;
    }

    // 初始化日志：文件采用同步写入（非缓冲），保证 MCP 长连接进程下日志也即时落盘。
    // 控制台目标：cli 与默认 MCP stdio 模式都走 stderr（stdout 是 JSON-RPC 协议通道，
    // 任何非协议输出都会破坏 NDJSON 帧边界，导致客户端 json.loads 失败）；
    // 仅 --ui（HTTP）模式可用 stdout。
    let console_target = if ui_enabled {
        logging::ConsoleTarget::Stdout
    } else {
        logging::ConsoleTarget::Stderr
    };
    logging::init_logging(console_log, console_target);

    // 初始化部门/access_key 管理库（db-compat-sdk，默认 sqlite cbm_admin.db）。
    // 失败仅告警不退出：此后所有数据工具调用会 fail-closed（unauthorized），
    // 直到管理员修正 CBM_DB_URL 后重启。
    let admin_cfg = cbm_admin::Config::from_env();
    match cbm_admin::init(&admin_cfg) {
        Ok(db) => tracing::info!(
            "admin store ready (db={}, auth_required={}, admin_api_key={})",
            db.cfg.db_url,
            db.cfg.auth_required,
            if db.cfg.admin_api_key.is_some() { "set" } else { "unset" }
        ),
        Err(e) => tracing::warn!(
            error = %e,
            "admin store unavailable — department access keys cannot be verified; \
             data tool calls will be rejected until CBM_DB_URL is fixed and the process restarted"
        ),
    }

    // create-superuser: `codebase-memory-mcp create-superuser --username <u> --password <p> [--display-name <d>]`
    // Creates (or promotes) a platform administrator account — the built-in
    // `superuser` role grants full admin access via a normal login Bearer token.
    if args.get(1).map(String::as_str) == Some("create-superuser") {
        let mut username = "";
        let mut password = "";
        let mut display_name = "";
        let mut i = 2;
        while i < argc {
            match args[i].as_str() {
                "--username" | "-u" => {
                    if i + 1 < argc {
                        username = &args[i + 1];
                    }
                    i += 2;
                }
                "--password" | "-p" => {
                    if i + 1 < argc {
                        password = &args[i + 1];
                    }
                    i += 2;
                }
                "--display-name" | "-d" => {
                    if i + 1 < argc {
                        display_name = &args[i + 1];
                    }
                    i += 2;
                }
                _ => i += 1,
            }
        }
        if username.is_empty() || password.is_empty() {
            eprintln!(
                "usage: codebase-memory-mcp create-superuser --username <u> --password <p> [--display-name <d>]"
            );
            std::process::exit(1);
        }
        match cbm_admin::global() {
            Some(admin) => match admin.create_superuser(username, password, display_name) {
                Ok(user) => {
                    println!(
                        "{}",
                        serde_json::json!({
                            "status": "ok",
                            "user": user,
                            "db_url": admin.cfg.db_url,
                            "message": format!(
                                "superuser account '{}' is ready — log in via /api/auth/login and use the Bearer token for all /api/admin/* calls (make sure your server uses the same CBM_DB_URL: {})",
                                user.username, admin.cfg.db_url
                            ),
                        })
                    );
                }
                Err(e) => {
                    eprintln!("create-superuser failed: {}", e);
                    std::process::exit(1);
                }
            },
            None => {
                eprintln!("admin store not initialised — check CBM_DB_URL");
                std::process::exit(1);
            }
        }
        return;
    }

    if explicit_cli {
        // CLI mode: `codebase-memory-mcp cli <tool> [--args-file <path>] [--flags...]`
        //
        // Protocol (used by testhub_platform_cnb's cbm_code_tools.py):
        //   codebase-memory-mcp cli <tool> --args-file <tmpfile.json>
        //   → stdout: JSON result of the tool call
        //   → exit code 0 on success, non-zero on error
        let tool_name = args.get(2).map(|s| s.as_str()).unwrap_or("");
        if tool_name.is_empty() {
            tracing::error!("codebase-memory-mcp: usage: cli <tool> [--args-file <path>]");
            std::process::exit(1);
        }

        let mut tool_args = serde_json::json!({});
        let mut i = 3;
        while i < argc {
            if args[i] == "--args-file" && i + 1 < argc {
                let path = &args[i + 1];
                match std::fs::read_to_string(path) {
                    Ok(content) => {
                        tool_args = serde_json::from_str(&content)
                            .unwrap_or(serde_json::json!({}));
                    }
                    Err(e) => {
                        tracing::error!(
                            "codebase-memory-mcp: cannot read args file '{}': {}",
                            path,
                            e
                        );
                        std::process::exit(1);
                    }
                }
                i += 2;
            } else {
                i += 1;
            }
        }

        let result = cbm_mcp::server::call_tool(tool_name, &tool_args);
        if result.is_error {
            // 协议输出：错误结果走 stderr，供调用方（cbm_code_tools.py）解析。
            eprintln!("{}", result.text);
            std::process::exit(1);
        }
        // 协议输出：成功结果必须写 stdout（JSON），不可改用日志。
        println!("{}", result.text);
        return;
    }

    if ui_enabled {
        // Start the HTTP server (async).
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build tokio runtime");
        tracing::info!("starting HTTP UI server on port {}", ui_port);
        rt.block_on(async {
            if let Err(e) = cbm_http::run(ui_port).await {
                tracing::error!("codebase-memory-mcp: HTTP server error: {}", e);
                std::process::exit(1);
            }
        });
    } else {
        // Default: MCP stdio server.
        cbm_mcp::server::run();
    }
}

fn help() {
    println!(
        r#"codebase-memory-mcp (Rust port) {}
Usage:
  codebase-memory-mcp [--version] [--help]
  codebase-memory-mcp --ui=true [--port=9749] [--console-log=on|off]
  codebase-memory-mcp cli <tool> [--flags...]
  codebase-memory-mcp create-superuser --username <u> --password <p> [--display-name <d>]
  codebase-memory-mcp install
  codebase-memory-mcp uninstall
  codebase-memory-mcp update
  codebase-memory-mcp config [set|get|list] [key [value]]

The default (no subcommand, no --ui) starts the MCP stdio server.

Department access control (default: ENFORCED):
  All data tool calls must carry a valid access_key (cbm_...) bound to a
  department. Admin tools (admin_*) manage departments/keys/projects.

Environment variables:
  CBM_DB_URL           Relational DB for departments/access keys (default:
                       sqlite <cache>/cbm_admin.db; mysql/postgres also work)
  CBM_AUTH_REQUIRED    true|false — enforce access_key on every tool call
                       (default true)
  CBM_ADMIN_API_KEY    Key for admin operations. Over HTTP, admin APIs are
                       refused when unset; stdio/CLI callers pass it as the
                       admin_key argument.
  CBM_CACHE_DIR        Knowledge-graph cache dir (default ~/.cache/...)
  CBM_LOG_DIR          Log dir (default <cache>/logs)

Bootstrap (first run):
  1. set CBM_ADMIN_API_KEY and start the server
  2. call admin_create_department {{"name":"<dept>","admin_key":"<key>"}}
     → returns the department's plaintext access_key (shown once)
  3. call admin_bind_project {{"project":"<proj>","department_id":<id>,
     "admin_key":"<key>"}} to bind indexed projects to the department
  4. clients call data tools with {{"access_key":"<key>", ...}}

Subcommands:
  cli    One-shot tool invocation (same CLI API as C build)
  create-superuser
         Create (or promote) a platform administrator account. The built-in
         `superuser` role unlocks every /api/admin/* endpoint via a normal
         login Bearer token (no CBM_ADMIN_API_KEY needed).
         Example: codebase-memory-mcp create-superuser --username admin \
                  --password 'change-me' --display-name '平台管理员'
  install, uninstall, update, config  (not yet implemented)

The --ui flag starts the HTTP server with the graph visualization UI.
  --ui=true             Enable the web UI
  --port=N              HTTP port (default 9749)
  --console-log=on|off  Toggle console log output (default on).
                        Logs are always written to logs/cbm.YYYY-MM-DD.log.
                        With --ui=true, API docs are served at /apidocs.
"#,
        env!("CARGO_PKG_VERSION")
    );
}
