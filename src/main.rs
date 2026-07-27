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
  codebase-memory-mcp install
  codebase-memory-mcp uninstall
  codebase-memory-mcp update
  codebase-memory-mcp config [set|get|list] [key [value]]

The default (no subcommand, no --ui) starts the MCP stdio server.

Subcommands:
  cli    One-shot tool invocation (same CLI API as C build)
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
