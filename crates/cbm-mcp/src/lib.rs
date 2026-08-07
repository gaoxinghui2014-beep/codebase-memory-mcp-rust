//! cbm-mcp: MCP JSON-RPC server with 15 byte-compatible tools + 7 admin tools.
//! Used as a library by the binary and the optional HTTP server.

pub mod auth;
pub mod prompts;
pub mod protocol;
pub mod result;
pub mod schema;
pub mod server;
pub mod toon;
