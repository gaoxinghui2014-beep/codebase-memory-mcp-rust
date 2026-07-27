//! 日志初始化：文件（按天滚动）+ 控制台双写。
//!
//! - 文件始终写入 `<项目根>/logs/cbm.YYYY-MM-DD.log`，按天滚动。
//!   日志目录的解析见 [`resolve_log_dir`]——**不依赖 cwd**，
//!   无论进程是被谁拉起、cwd 在哪，日志都稳定落在 CBM 自己的 logs 目录。
//! - **文件采用同步写入**（非 NonBlocking 缓冲）。这是为了在 MCP 长连接模式下
//!   也能即时看到日志：NonBlocking 的缓冲只在进程退出时（WorkerGuard drop）flush，
//!   而 MCP server 进程长期存活不退出，会导致日志堆在内存缓冲、文件为空。
//!   CBM 日志量小，同步写盘开销可忽略。
//! - 控制台由 `console_enabled` 开关控制（CLI `--console-log=on|off`）。
//! - `console_target` 决定控制台日志写到 stdout 还是 stderr：
//!   - CLI / MCP stdio 模式必须用 stderr，因为 stdout 是协议通道（`println!` /
//!     `write_response` 输出 JSON-RPC），任何非协议输出都会破坏 NDJSON 帧边界。
//!   - UI（HTTP）模式可用 stdout。

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer};

/// 控制台日志输出目标。
#[derive(Clone, Copy)]
pub enum ConsoleTarget {
    /// 写标准输出（适用于 UI / MCP stdio 模式）。
    Stdout,
    /// 写标准错误（适用于 CLI 模式，避免污染 stdout 协议输出）。
    Stderr,
}

/// 解析日志目录，优先级：
/// 1. `CBM_LOG_DIR` 环境变量（显式指定，最可靠）
/// 2. 可执行文件所在位置往上回溯，找到含 `logs/` 子目录的祖先（即 CBM 项目根）
/// 3. 退回到相对 cwd 的 `logs/`（保底，旧行为）
///
/// 这样无论进程是被 `cargo run`、直接执行、还是被外部程序（如 testhub）
/// 通过 subprocess 拉起（cwd 不可控），日志都稳定写到 CBM 自己的 logs 目录。
fn resolve_log_dir() -> PathBuf {
    // 1. 显式环境变量优先
    if let Ok(dir) = std::env::var("CBM_LOG_DIR") {
        let p = PathBuf::from(dir);
        if p.is_absolute() {
            return p;
        }
    }

    // 2. 基于可执行文件位置往上找项目根（含 logs/ 目录的祖先）
    if let Ok(exe) = std::env::current_exe() {
        // exe 通常在 <root>/target/(debug|release)/ 下，往上最多回溯 5 级查找 logs/
        let mut cur = exe.parent().map(PathBuf::from);
        for _ in 0..6 {
            if let Some(dir) = cur.as_ref() {
                if dir.join("logs").is_dir() {
                    return dir.join("logs");
                }
                cur = dir.parent().map(PathBuf::from);
            } else {
                break;
            }
        }
    }

    // 3. 保底：相对 cwd（旧行为）
    PathBuf::from("logs")
}

/// 一个 `MakeWriter` 实现：内部用 `Mutex` 持有 rolling appender，
/// 每次写日志时同步、立即写盘（非缓冲）。
/// 这样在 MCP 长连接模式下（进程长期不退出）日志也能即时落盘、可见。
struct SyncFileWriter(Mutex<tracing_appender::rolling::RollingFileAppender>);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SyncFileWriter {
    type Writer = SyncFileGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        // 每条日志各取一次锁，立即写盘。日志量小，锁竞争可忽略。
        SyncFileGuard(self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// 持有 MutexGuard 的 writer 包装，实现 Write 时同步落盘。
struct SyncFileGuard<'a>(std::sync::MutexGuard<'a, tracing_appender::rolling::RollingFileAppender>);

impl<'a> Write for SyncFileGuard<'a> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // 写入后立即 flush：RollingFileAppender 内部用 BufWriter，
        // 若不强制 flush，数据会滞留在它的缓冲区里（tracing 写完一条日志不会主动调 flush）。
        // 这是 MCP 长连接场景下日志能即时可见的关键。
        let n = self.0.write(buf)?;
        let _ = self.0.flush();
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// 初始化全局 tracing subscriber。
///
/// `console_enabled` 为 `false` 时只写文件，不写控制台。
/// 文件采用**同步写入**（非缓冲），保证 MCP 长连接模式下日志也即时落盘。
pub fn init_logging(console_enabled: bool, console_target: ConsoleTarget) {
    // 日志级别：尊重 RUST_LOG，默认 info。
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"));

    // 解析日志目录（不依赖 cwd），并确保目录存在。
    let log_dir = resolve_log_dir();
    let _ = std::fs::create_dir_all(&log_dir);

    // 文件 writer：按天滚动，写到 <log_dir>/cbm.YYYY-MM-DD.log。
    let file_appender = tracing_appender::rolling::daily(&log_dir, "cbm.log");

    // 在控制台打印一行日志目录提示（用 eprintln 避免污染 stdout 协议输出），
    // 方使用者定位日志文件。仅在 console 开启时打印。
    if console_enabled {
        eprintln!("[logging] file appender -> {}", log_dir.display());
    }

    // 同步 writer：用 Mutex 包裹 rolling appender，每条日志立即写盘。
    let sync_writer = SyncFileWriter(Mutex::new(file_appender));
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(sync_writer)
        .with_ansi(false) // 文件里不要 ANSI 颜色码
        .boxed();

    // 构造 subscriber：registry + filter + file layer 始终存在，
    // 控制台 layer 按 (enabled, target) 四种组合分别组装。
    use ConsoleTarget::*;
    match (console_enabled, console_target) {
        (false, _) => {
            tracing_subscriber::registry()
                .with(filter)
                .with(file_layer)
                .init();
        }
        (true, Stdout) => {
            tracing_subscriber::registry()
                .with(filter)
                .with(file_layer)
                .with(tracing_subscriber::fmt::layer().with_writer(std::io::stdout))
                .init();
        }
        (true, Stderr) => {
            tracing_subscriber::registry()
                .with(filter)
                .with(file_layer)
                .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
                .init();
        }
    }
}


