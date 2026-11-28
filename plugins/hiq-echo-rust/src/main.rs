//! HIQ official Rust plugin example.
//!
//! This is a deliberately small MCP stdio server. The important part is the
//! packaging contract: HIQ/Dima start the compiled binary as a child process;
//! there is no JS runtime, FFI or CGO. The MCP wire protocol and lifecycle are
//! provided by `modelcontextprotocol/rust-sdk` (`rmcp`).
//!
//! Tool surface:
//! - `echo`: return the supplied text
//! - `hiq_plugin_info`: identify the plugin runtime

use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router, ServerHandler, ServiceExt,
};

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct EchoRequest {
    /// Text to return unchanged.
    text: String,
}

#[derive(Debug, Clone)]
struct EchoPlugin {
    tool_router: ToolRouter<Self>,
}

impl EchoPlugin {
    fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
        }
    }
}

#[tool_router]
impl EchoPlugin {
    #[tool(description = "Echo text unchanged. Used to verify that HIQ loaded a Rust MCP plugin.")]
    fn echo(&self, Parameters(EchoRequest { text }): Parameters<EchoRequest>) -> String {
        text
    }

    #[tool(description = "Report the plugin name, version and runtime.")]
    fn hiq_plugin_info(&self) -> String {
        format!(
            "{} {} runtime=rust protocol=mcp-stdio",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION")
        )
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for EchoPlugin {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("HIQ official Rust MCP plugin")
            .with_server_info(rmcp::model::Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let server = EchoPlugin::new()
        .serve(rmcp::transport::stdio())
        .await?;
    server.waiting().await?;
    Ok(())
}

