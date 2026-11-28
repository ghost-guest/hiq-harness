//! HIQ long-term memory MCP server.
//!
//! The transport and tool lifecycle come from `modelcontextprotocol/rust-sdk`
//! (`rmcp`), the same SDK used by HIQ's official Rust plugin example. The
//! scope/budget rules live in `hiq-capabilities::memory`, copied from Deva.

use std::{collections::HashSet, env, path::PathBuf};

use hiq_capabilities::memory::{
    format_line, scope_kind, MemoryInput, MemoryScope, MemoryStore, MemoryTier, MemoryType,
};
use hiq_capabilities::persona::PersonaStore;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router, ServerHandler, ServiceExt,
};

#[derive(Debug, Clone)]
struct MemoryServer {
    store: MemoryStore,
    role_id: Option<String>,
    project_root: PathBuf,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ReadArgs {
    #[serde(default)]
    ids: Vec<String>,
    tier: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct WriteArgs {
    id: Option<String>,
    scope: Option<String>,
    tier: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    title: Option<String>,
    body: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct DeleteArgs {
    id: String,
}

impl MemoryServer {
    fn new() -> Self {
        let project_root = env::var_os("HIQ_PROJECT_ROOT")
            .map(PathBuf::from)
            .or_else(|| env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            store: MemoryStore::from_env(),
            role_id: active_role_id(),
            project_root,
            tool_router: filter_router(tool_allowlist()),
        }
    }

    fn scope(&self, kind: &str) -> Option<MemoryScope> {
        match kind {
            "global" => Some(MemoryScope::Global),
            "role" => self
                .role_id
                .clone()
                .map(|persona_id| MemoryScope::Role { persona_id }),
            "project" => Some(MemoryScope::Project {
                root: self.project_root.clone(),
            }),
            _ => None,
        }
    }

    fn scope_for_id(&self, id: &str) -> Option<MemoryScope> {
        self.scope(scope_kind(id)?)
    }

    fn default_scope(&self) -> MemoryScope {
        if self.role_id.is_some() {
            MemoryScope::Role {
                persona_id: self.role_id.clone().unwrap_or_default(),
            }
        } else {
            MemoryScope::Project {
                root: self.project_root.clone(),
            }
        }
    }

    fn index(&self, tier: Option<MemoryTier>) -> String {
        let mut out = Vec::new();
        for (kind, scope) in [
            ("global", Some(MemoryScope::Global)),
            (
                "role",
                self.role_id
                    .clone()
                    .map(|persona_id| MemoryScope::Role { persona_id }),
            ),
            (
                "project",
                Some(MemoryScope::Project {
                    root: self.project_root.clone(),
                }),
            ),
        ] {
            let Some(scope) = scope else {
                continue;
            };
            match self.store.list(&scope) {
                Ok(entries) if !entries.is_empty() => {
                    let filtered = entries
                        .iter()
                        .filter(|entry| tier.is_none_or(|wanted| entry.tier == wanted))
                        .collect::<Vec<_>>();
                    if filtered.is_empty() {
                        continue;
                    }
                    out.push(format!(
                        "【{}】{}",
                        kind,
                        tier.map(|tier| format!("（{}）", tier.label()))
                            .unwrap_or_default()
                    ));
                    out.extend(filtered.into_iter().map(format_line));
                }
                Ok(_) => {}
                Err(error) => out.push(format!("【{kind}】读取失败：{error}")),
            }
        }
        if out.is_empty() {
            "还没有记忆。".to_string()
        } else {
            out.join("\n")
        }
    }
}

/// The role's `HIQ_TOOL_ALLOW` reaches every HIQ sidecar through the temporary
/// MCP configuration. Absent = all memory tools, empty = none. Disabling at
/// the router is what makes the restriction real: `rmcp` rejects calls to a
/// disabled route even if a model guesses the name.
fn tool_allowlist() -> Option<HashSet<String>> {
    env::var("HIQ_TOOL_ALLOW").ok().map(|value| {
        value
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    })
}

fn filter_router(allowed: Option<HashSet<String>>) -> ToolRouter<MemoryServer> {
    let mut router = MemoryServer::tool_router();
    if let Some(allowed) = allowed {
        for tool in router.list_all() {
            if !allowed.contains(tool.name.as_ref()) {
                router.disable_route(tool.name);
            }
        }
    }
    router
}

/// The bridge injects the role index into the system prompt, but MCP stdio is
/// a separate process and does not inherit per-session environment. Fall back
/// to the persisted default role so `r_*` memory ids can still be read in the
/// session that received them. An explicit `HIQ_PERSONA_ID` wins for launchers
/// that pin a role.
fn active_role_id() -> Option<String> {
    env::var("HIQ_PERSONA_ID")
        .ok()
        .filter(|id| !id.is_empty())
        .or_else(|| PersonaStore::from_env().default_id().ok().flatten())
}

#[tool_router]
impl MemoryServer {
    #[tool(
        description = "读取长期记忆。带 ids 时返回指定记忆的正文；不带 ids 时返回全局、角色和当前项目的索引，可用 tier=core|index|archive 只列出某一层（archive 默认不注入）。"
    )]
    fn memory_read(&self, Parameters(ReadArgs { ids, tier }): Parameters<ReadArgs>) -> String {
        if ids.is_empty() {
            let tier = match tier.as_deref() {
                None | Some("") => None,
                Some(value) => match MemoryTier::parse(value) {
                    Some(tier) => Some(tier),
                    None => return "tier 只能是 core / index / archive。".into(),
                },
            };
            return self.index(tier);
        }
        let mut out = Vec::new();
        for id in ids {
            match self.store.read(
                &[id.clone()],
                self.role_id.as_deref(),
                Some(&self.project_root),
            ) {
                Ok(found) if found.is_empty() => out.push(format!("[{id}] 不存在")),
                Ok(found) => {
                    for (where_, entry) in found {
                        out.push(format!(
                            "[{}] {} · {}（{}）\n{}",
                            entry.id,
                            entry.kind.label(),
                            entry.title,
                            where_,
                            if entry.body.is_empty() {
                                "（无正文）"
                            } else {
                                entry.body.as_str()
                            }
                        ));
                    }
                }
                Err(error) => out.push(format!("[{id}] 读取失败：{error}")),
            }
        }
        out.join("\n\n")
    }

    #[tool(
        description = "写入或更新一条长期记忆。新增时 type/title 必填；带 id 时省略 scope 会按 id 前缀定位。tier=core 常驻正文、index 只注入标题（默认）、archive 不注入。标题 ≤60 字，正文 ≤1500 字。"
    )]
    fn memory_write(&self, Parameters(args): Parameters<WriteArgs>) -> String {
        let id = args.id.as_deref().filter(|id| !id.trim().is_empty());
        let scope = if let Some(scope) = args.scope.as_deref() {
            match self.scope(scope) {
                Some(scope) => scope,
                None => {
                    return "scope 只能是 global / role / project，且 role 需要当前有角色。".into()
                }
            }
        } else if let Some(id) = id {
            match self.scope_for_id(id) {
                Some(scope) => scope,
                None => return format!("无法从 id {id} 判断记忆作用域。"),
            }
        } else {
            self.default_scope()
        };
        if let Some(id) = id {
            if let Some(kind) = self.scope_for_id(id) {
                if std::mem::discriminant(&kind) != std::mem::discriminant(&scope) {
                    return format!("id {id} 属于另一个作用域；更新时请省略 scope。");
                }
            }
        }
        let kind = match args.kind.as_deref().and_then(MemoryType::parse) {
            Some(kind) => Some(kind),
            None if id.is_some() => None,
            None => return "缺少有效的 type（user / feedback / project / reference）。".into(),
        };
        let tier = match args.tier.as_deref() {
            None | Some("") => None,
            Some(value) => match MemoryTier::parse(value) {
                Some(tier) => Some(tier),
                None => return "tier 只能是 core / index / archive。".into(),
            },
        };
        match self.store.write(
            &scope,
            id,
            MemoryInput {
                kind,
                tier,
                title: args.title,
                body: args.body,
            },
        ) {
            Ok(written) => format!(
                "已{}（{}）：{}",
                if written.created { "记住" } else { "更新" },
                scope_kind(&written.entry.id).unwrap_or("memory"),
                format_line(&written.entry)
            ),
            Err(error) => format!("未写入：{error}"),
        }
    }

    #[tool(description = "删除一条长期记忆，按 id 前缀定位全局 / 角色 / 项目作用域。")]
    fn memory_delete(&self, Parameters(DeleteArgs { id }): Parameters<DeleteArgs>) -> String {
        let Some(scope) = self.scope_for_id(&id) else {
            return format!("无法从 id {id} 判断记忆作用域。");
        };
        match self.store.delete(&scope, &id) {
            Ok(Some(entry)) => format!("已删除：{}", format_line(&entry)),
            Ok(None) => format!("不存在 id 为 {id} 的记忆。"),
            Err(error) => format!("删除失败：{error}"),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for MemoryServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("HIQ long-term memory: global / role / project scopes")
            .with_server_info(rmcp::model::Implementation::new(
                "hiq-memory-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let server = MemoryServer::new().serve(rmcp::transport::stdio()).await?;
    server.waiting().await?;
    Ok(())
}
