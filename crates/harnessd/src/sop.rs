//! L6 编排的桌面入口。
//!
//! 调度语义全部来自 `harness-orchestrate`（LoopForge 的移植）：节点在所有上游
//! `succeeded` 后才就绪，分支一满足依赖就跑，运行前冻结工作流快照。这里只做
//! **传输**——把 DAG 映射到 composer 的 prompt 通道，和 `/goal` 同一个套路，
//! 不新增 RPC、不改界面。
//!
//! 两条来自 LoopForge 的纪律：
//! - 「No AI where AI is not needed」：`Script` / `PreviewBuild` 是确定性命令，
//!   在本进程里直接跑，不花一个模型回合。
//! - 人工网关是正常节点，不是失败：`HumanGate` 走 `wait_human`，等
//!   `/sop approve|reject`，不伪造一次失败。
//!
//! Agent 节点的执行方式：把角色和节点名拼成一条带标记的 prompt，交给当前会话
//! 的引擎跑；回合结束后由 `sop_auto_continue` 读 `SOP_NODE_COMPLETE` /
//! `SOP_NODE_FAILED` 回写节点状态，再推进下一批。这样 agent 看到的上下文就是
//! 用户看到的那个会话，不需要另起一套子代理协议。

use anyhow::{bail, Context, Result};
use harness_orchestrate::{Node, NodeStatus, RunState, Workflow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const COMPLETE_MARKER: &str = "SOP_NODE_COMPLETE";
pub const FAILED_MARKER: &str = "SOP_NODE_FAILED";

/// `<workspace>/.harness/sop-run.json` 的形状。
///
/// `active` 是「已经把回合发出去、等它回写」的节点。单独存一个字段而不是从
/// `NodeStatus::Running` 推断，是因为 harnessd 重启后 Running 无法区分
/// 「正在跑」和「进程死在半路」，那会变成一次静默的假进度。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SopRun {
    #[serde(default)]
    pub run: Option<RunState>,
    #[serde(default)]
    pub active: Option<String>,
}

pub struct SopStore {
    dir: PathBuf,
}

impl SopStore {
    pub fn in_workspace(workspace: &Path) -> Self {
        Self {
            dir: workspace.join(".harness"),
        }
    }

    pub fn workflow_path(&self) -> PathBuf {
        self.dir.join("sop.json")
    }

    pub fn run_path(&self) -> PathBuf {
        self.dir.join("sop-run.json")
    }

    pub fn load_workflow(&self) -> Result<Option<Workflow>> {
        let path = self.workflow_path();
        if !path.exists() {
            return Ok(None);
        }
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("读取 {}", path.display()))?;
        let wf: Workflow = serde_json::from_str(&text)
            .with_context(|| format!("解析 {}（需要 Workflow JSON）", path.display()))?;
        wf.validate()
            .with_context(|| format!("{} 的 DAG 不合法", path.display()))?;
        Ok(Some(wf))
    }

    pub fn load_run(&self) -> Result<SopRun> {
        let path = self.run_path();
        if !path.exists() {
            return Ok(SopRun::default());
        }
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("读取 {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("解析 {}", path.display()))
    }

    pub fn save_run(&self, file: &SopRun) -> Result<()> {
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("创建 {}", self.dir.display()))?;
        let path = self.run_path();
        let text = serde_json::to_string_pretty(file)?;
        std::fs::write(&path, text).with_context(|| format!("写入 {}", path.display()))
    }

    pub fn clear_run(&self) -> Result<()> {
        let path = self.run_path();
        if path.exists() {
            std::fs::remove_file(&path).with_context(|| format!("删除 {}", path.display()))?;
        }
        Ok(())
    }
}

/// 一次推进的结果。
pub enum SopStep {
    /// 已经把回合交给引擎；这些是它的开场事件。
    Turn {
        reply: String,
        events: Vec<crate::protocol::UiEvent>,
    },
    /// 没有回合可发（完成、等人、或只是状态查询）。
    Idle(String),
}

pub fn missing_workflow_message(store: &SopStore) -> String {
    format!(
        "没有找到 SOP 工作流：{}\n\
         新建一个 Workflow JSON 即可，例如：\n\
         {{\n  \"id\": \"build-test\",\n  \"name\": \"构建并测试\",\n  \
         \"nodes\": [\n    {{\"id\":\"build\",\"name\":\"构建\",\"kind\":{{\"type\":\"script\",\"command\":\"cargo build\"}}}},\n    \
         {{\"id\":\"test\",\"name\":\"测试\",\"kind\":{{\"type\":\"script\",\"command\":\"cargo test\"}}}},\n    \
         {{\"id\":\"review\",\"name\":\"评审\",\"kind\":{{\"type\":\"human_gate\",\"ask\":\"改动是否可接受？\"}}}}\n  ],\n  \
         \"edges\": [\n    {{\"from\":\"build\",\"to\":\"test\"}},\n    {{\"from\":\"test\",\"to\":\"review\"}}\n  ]\n}}\n\
         然后 `/sop run`。",
        store.workflow_path().display()
    )
}

/// 把工作流和运行状态渲染成一段 composer 能直接显示的文本。
pub fn render(workflow: &Workflow, run: Option<&RunState>) -> String {
    let mut out = format!("SOP：{}（{}）\n", workflow.name, workflow.id);
    for node in &workflow.nodes {
        let status = run
            .map(|r| r.status_of(&node.id))
            .unwrap_or(NodeStatus::Pending);
        out.push_str(&format!(
            "{} {} · {} · {}\n",
            glyph(status),
            node.name,
            node.kind.label(),
            status_label(status)
        ));
    }
    if let Some(run) = run {
        out.push_str(&format!(
            "\n运行 {} · 成功 {}/{} · 返工 {}",
            run.id,
            run.succeeded_count(),
            run.nodes.len(),
            run.total_reworks
        ));
    }
    out.push_str("\n\n`/sop run` 推进 · `/sop approve <id>` / `/sop reject <id>` 裁决网关 · `/sop reset` 重来");
    out
}

fn glyph(status: NodeStatus) -> &'static str {
    match status {
        NodeStatus::Pending => "·",
        NodeStatus::Running => "▶",
        NodeStatus::Succeeded => "✓",
        NodeStatus::Failed => "✗",
        NodeStatus::WaitingHuman => "⏸",
        NodeStatus::Skipped => "–",
    }
}

fn status_label(status: NodeStatus) -> &'static str {
    match status {
        NodeStatus::Pending => "待运行",
        NodeStatus::Running => "运行中",
        NodeStatus::Succeeded => "已完成",
        NodeStatus::Failed => "失败",
        NodeStatus::WaitingHuman => "等待人工裁决",
        NodeStatus::Skipped => "已跳过",
    }
}

/// 确定性节点的执行结果。只保留尾部：SOP 的日志是给人看的进度，不是归档。
pub(crate) fn run_script(workspace: &Path, command: &str) -> Result<String> {
    let output = shell_command(command)
        .current_dir(workspace)
        .output()
        .with_context(|| format!("启动脚本 `{command}`"))?;
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    if !output.status.success() {
        bail!(
            "退出码 {}：{}",
            output.status.code().unwrap_or(-1),
            tail(&text, 400)
        );
    }
    Ok(tail(&text, 400))
}

/// Build the platform shell. Windows has no `sh` in a stock install; the
/// scripts in a workflow are written by the user, so `cmd /C` is the least
/// surprising interpreter there. POSIX keeps `sh -c`.
fn shell_command(command: &str) -> std::process::Command {
    #[cfg(windows)]
    {
        let mut child = std::process::Command::new("cmd");
        child.arg("/C").arg(command);
        child
    }
    #[cfg(not(windows))]
    {
        let mut child = std::process::Command::new("sh");
        child.arg("-c").arg(command);
        child
    }
}

fn tail(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }
    let skipped: String = trimmed
        .chars()
        .skip(trimmed.chars().count() - limit)
        .collect();
    format!("…{skipped}")
}

pub(crate) fn agent_prompt(workflow: &Workflow, node: &Node, role: &str) -> String {
    let mut upstream: Vec<&str> = workflow
        .edges
        .iter()
        .filter(|e| e.to == node.id)
        .map(|e| e.from.as_str())
        .collect();
    upstream.sort_unstable();
    let upstream = if upstream.is_empty() {
        "无".to_string()
    } else {
        upstream.join(", ")
    };
    format!(
        "[SOP「{}」节点 {}「{}」· 角色 {}]\n\
         上游节点：{}。只做本节点这一件事，不要顺手改无关的东西。\n\
         完成时在最后一行单独写 {}；做不下去时在最后一行写 {} 并说明卡在哪里。",
        workflow.name, node.id, node.name, role, upstream, COMPLETE_MARKER, FAILED_MARKER
    )
}
