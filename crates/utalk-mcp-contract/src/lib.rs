//! The contract between the `utalk-mcp` stdio adapter and the desktop MCP host:
//! endpoint naming and the closed tool list with typed arguments. No runtime,
//! storage or desktop dependencies, so the adapter can never open the database.
pub mod args;
pub mod ipc;
pub mod tools;
