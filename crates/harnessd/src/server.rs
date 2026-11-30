//! The supervisor: where all four seams meet.
//!
//! It is deliberately a *client* of the engine, which is what lets guard veto work
//! without patching 558k lines: codewhale asks its client for approval before a
//! command runs (`item/commandExecution/requestApproval`), and our answer to that
//! reverse request is the veto.

use anyhow::{bail, Context, Result};
use harness_orchestrate::next_batch;
use serde_json::{json, Value};

use crate::cacheguard::{Advice, CacheGuard};
use crate::engine::Engine;
use crate::goal::{Goal, GoalStatus, GoalStore};
use crate::guards::{GuardBridge, Verdict};
use crate::mapping::{map, Action, SessionState};
use crate::permission;
use crate::plugins::PluginHost;
use crate::protocol::{ui_kind_for, Frame, Kind, UiEvent};
use crate::session;
use crate::sop::{SopRun, SopStep, SopStore};
use crate::steer::{SafePoint, SteerGate, SteerMode};
use crate::timebus::{digest, Log};

pub struct Supervisor<E: Engine> {
    pub engine: E,
    pub log: Log,
    pub guards: GuardBridge,
    pub steer: SteerGate,
    pub cache: CacheGuard,
    pub plugins: PluginHost,
    pub state: SessionState,
    /// Where project memory lives (`.harness/memory.json`). Captured from the
    /// process cwd because each session's harnessd is spawned with that
    /// session's workspace as its cwd; tests overwrite it to stay parallel-safe
    /// (changing the process cwd in a test would affect every other test).
    workspace: std::path::PathBuf,
    text_buffer: String,
    /// Last assistant text of the current/last turn. Goal mode uses it to see
    /// the agent's own `GOAL_COMPLETE` marker; `text_buffer` is consumed when
    /// the item completes, so it cannot serve that purpose.
    last_assistant_text: String,
    /// 思考增量。单独一条缓冲：它不进 assistant 正文的日志条目，
    /// 但回放时要能和正文分开（正文是结论，思考是过程）。
    reasoning_buffer: String,
    /// 本轮内出现过的工具调用签名 → 次数。返工率就是从这里量的：
    /// 同一条命令在一轮里被执行两次，才是真的"重做"。
    tool_seen: std::collections::HashMap<String, u32>,
    approvals: u64,
    denials: u64,
    /// True only on the Orbit channel. Supervised approvals need a real human;
    /// a stdio/CLI caller has no approval bar, so it must not be told "accept"
    /// on the user's behalf.
    ui_approvals: bool,
    /// Engine approval frames waiting for an `extension_ui_response`.
    pending_ui: std::collections::HashMap<String, PendingUiApproval>,
    /// Extension-UI requests produced while pumping engine frames. They are
    /// drained into the normal `UiEvent` stream on the same tick.
    ui_outbox: Vec<UiEvent>,
    /// Test/operator override; production reads the access file live so a UI
    /// change takes effect without restarting the session.
    access_override: Option<permission::AccessMode>,
}

struct PendingUiApproval {
    engine_id: u64,
    tool: String,
    command: String,
}

impl<E: Engine> Supervisor<E> {
    pub fn new(engine: E, log: Log, window_tokens: u64) -> Self {
        Self {
            engine,
            log,
            guards: GuardBridge::new(),
            steer: SteerGate::new(SteerMode::Immediate),
            cache: CacheGuard::new(window_tokens),
            plugins: PluginHost::new(),
            state: SessionState::default(),
            workspace: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
            text_buffer: String::new(),
            last_assistant_text: String::new(),
            reasoning_buffer: String::new(),
            tool_seen: std::collections::HashMap::new(),
            approvals: 0,
            denials: 0,
            ui_approvals: false,
            pending_ui: std::collections::HashMap::new(),
            ui_outbox: Vec::new(),
            access_override: None,
        }
    }

    /// Point project-memory recall at `dir` instead of the process cwd.
    /// Tests use this; production gets the right value from the process cwd
    /// because `PiClient` spawns each harnessd inside its session's workspace.
    pub fn set_workspace(&mut self, dir: std::path::PathBuf) {
        self.workspace = dir;
    }

    fn goal_store(&self) -> GoalStore {
        GoalStore::in_workspace(&self.workspace)
    }

    fn goal_reply(message: String, goal: Option<&Goal>) -> (Value, Vec<UiEvent>) {
        let events = vec![
            UiEvent::new("turn_start", json!({})),
            UiEvent::new("text_delta", json!({ "delta": message })),
            UiEvent::new("turn_end", json!({})),
        ];
        (
            json!({
                "output": message,
                "goal": goal.map(Goal::to_json),
            }),
            events,
        )
    }

    /// `/goal` is deliberately a prompt-level command: Orbit already knows how
    /// to send a prompt and render events, so goal mode needs no new RPC
    /// surface or bespoke dialog. It is answered locally (no engine turn) and
    /// emits a normal turn-start/delta/turn-end sequence so the UI closes the
    /// turn instead of waiting forever.
    fn handle_goal_command(&mut self, text: &str) -> Result<(Value, Vec<UiEvent>)> {
        let rest = text
            .trim()
            .strip_prefix("/goal")
            .unwrap_or("")
            .trim()
            .to_string();
        let store = self.goal_store();
        let mut goal = store.load()?;

        match rest.as_str() {
            "" | "status" => {
                let message = match goal.as_ref() {
                    Some(g) => format!(
                        "目标：{}\n状态：{} · 自动回合 {}/{}{}",
                        g.objective,
                        g.status.as_str(),
                        g.auto_turns,
                        g.max_auto_turns,
                        match g.token_budget {
                            Some(b) => format!(" · token {}/{}", g.tokens_used, b),
                            None => String::new(),
                        }
                    ),
                    None => "当前没有目标。用 `/goal <目标>` 设置。".to_string(),
                };
                Ok(Self::goal_reply(message, goal.as_ref()))
            }
            "pause" => {
                let mut g = goal.context("没有目标可暂停")?;
                g.status = GoalStatus::Paused;
                g.updated_at_ms = crate::goal::now_ms();
                store.save(&g)?;
                goal = Some(g);
                Ok(Self::goal_reply(
                    "目标已暂停。用 `/goal resume` 继续。".into(),
                    goal.as_ref(),
                ))
            }
            "resume" => {
                let mut g = goal.context("没有目标可继续")?;
                g.status = GoalStatus::Active;
                g.updated_at_ms = crate::goal::now_ms();
                store.save(&g)?;
                goal = Some(g);
                Ok(Self::goal_reply("目标已恢复。".into(), goal.as_ref()))
            }
            "done" => {
                let mut g = goal.context("没有目标可完成")?;
                g.status = GoalStatus::Complete;
                g.updated_at_ms = crate::goal::now_ms();
                store.save(&g)?;
                goal = Some(g);
                Ok(Self::goal_reply("目标已标记完成。".into(), goal.as_ref()))
            }
            "clear" => {
                store.clear()?;
                Ok(Self::goal_reply("目标已清除。".into(), None))
            }
            objective => {
                let mut g = Goal::new(objective, None);
                g.updated_at_ms = crate::goal::now_ms();
                store.save(&g)?;
                goal = Some(g);
                Ok(Self::goal_reply(
                    format!("目标已设置：{objective}\n开始自动推进；完成后我会停下。"),
                    goal.as_ref(),
                ))
            }
        }
    }

    /// L5 desktop closeout: an uncertain side effect blocks new work until a
    /// human says whether it happened. The two answers map to the two safe
    /// states in the projection: `rolled_back` (safe to retry) and
    /// `committed` (do not re-run).
    fn handle_resolve_command(&mut self, text: &str) -> Result<(Value, Vec<UiEvent>)> {
        let action = text
            .trim()
            .strip_prefix("/resolve")
            .unwrap_or("")
            .trim()
            .to_string();
        let Some(blocked) = self.log.project().blocked().cloned() else {
            return Ok(Self::goal_reply("当前没有未决副作用。".into(), None));
        };
        let status = match action.as_str() {
            "retry" => "rolled_back",
            "done" | "committed" => "committed",
            _ => {
                return Ok(Self::goal_reply(
                    format!(
                        "有未决副作用：{} / {}。用 `/resolve retry`（没执行，允许重试）或 `/resolve done`（已执行，勿重跑）。",
                        blocked.tool, blocked.call_id
                    ),
                    None,
                ))
            }
        };
        self.log.append(
            "tool.call",
            json!({
                "call_id": blocked.call_id,
                "tool": blocked.tool,
                "status": status,
            }),
        )?;
        Ok(Self::goal_reply(
            format!("已裁决 {}：{}。", blocked.call_id, status),
            None,
        ))
    }

    fn sop_store(&self) -> SopStore {
        SopStore::in_workspace(&self.workspace)
    }

    /// `/sop` — L6 编排的 composer 入口。
    ///
    /// 和 `/goal` 一样走 prompt 通道：界面不需要新的 RPC、新的对话框。
    /// 区别是 `/sop run` 可能**发起一个真实回合**（Agent 节点），所以它返回的
    /// 是 turn 事件，而不是一条本地回复。
    fn handle_sop_command(&mut self, text: &str) -> Result<(Value, Vec<UiEvent>)> {
        let rest = text
            .trim()
            .strip_prefix("/sop")
            .unwrap_or("")
            .trim()
            .to_string();
        let store = self.sop_store();
        let Some(workflow) = store.load_workflow()? else {
            return Ok(Self::goal_reply(
                crate::sop::missing_workflow_message(&store),
                None,
            ));
        };
        let mut file = store.load_run()?;

        match rest.as_str() {
            "" | "status" => Ok(Self::goal_reply(
                crate::sop::render(&workflow, file.run.as_ref()),
                None,
            )),
            "reset" => {
                store.clear_run()?;
                Ok(Self::goal_reply(
                    "SOP 已重置。`/sop run` 重新开始。".into(),
                    None,
                ))
            }
            "run" => {
                let step = self.sop_advance(&store, &workflow, &mut file, true)?;
                self.finish_sop_step(step)
            }
            other => {
                let (action, id) = match other.split_once(char::is_whitespace) {
                    Some((a, b)) => (a, b.trim().to_string()),
                    None => (other, String::new()),
                };
                if action != "approve" && action != "reject" {
                    return Ok(Self::goal_reply(
                        "用法：`/sop status` · `/sop run` · `/sop approve <id>` · `/sop reject <id>` · `/sop reset`"
                            .into(),
                        None,
                    ));
                }
                let Some(mut run) = file.run.clone() else {
                    return Ok(Self::goal_reply(
                        "没有进行中的 SOP。先 `/sop run`。".into(),
                        None,
                    ));
                };
                let gate = if id.is_empty() {
                    run.nodes
                        .iter()
                        .find(|(_, n)| n.status == harness_orchestrate::NodeStatus::WaitingHuman)
                        .map(|(k, _)| k.clone())
                } else {
                    Some(id)
                };
                let Some(gate) = gate else {
                    return Ok(Self::goal_reply("当前没有等待裁决的节点。".into(), None));
                };
                run.human_verdict(&gate, action == "approve")?;
                file.run = Some(run);
                file.active = None;
                store.save_run(&file)?;
                let step = self.sop_advance(&store, &workflow, &mut file, false)?;
                self.finish_sop_step(step)
            }
        }
    }

    fn finish_sop_step(&mut self, step: SopStep) -> Result<(Value, Vec<UiEvent>)> {
        match step {
            SopStep::Turn { reply, events } => Ok((json!({ "output": reply }), events)),
            SopStep::Idle(message) => Ok(Self::goal_reply(message, None)),
        }
    }

    /// 推进 DAG，直到完成 / 等人 / 需要 agent 回合。
    ///
    /// 串行执行就绪节点是刻意的：Script 节点的副作用（构建、写文件）在同一
    /// 工作区里并发跑会互相踩，而 LoopForge 的「分支一满足依赖就跑」在这里
    /// 体现为**不等待同批最慢的**，不是必须并行。
    fn sop_advance(
        &mut self,
        store: &SopStore,
        workflow: &harness_orchestrate::Workflow,
        file: &mut SopRun,
        start: bool,
    ) -> Result<SopStep> {
        use harness_orchestrate::{FailureAction, NodeKind, RunStatus, Schedule};

        let fresh = file
            .run
            .as_ref()
            .map(|r| r.status != RunStatus::Running)
            .unwrap_or(true);
        if start && fresh {
            file.run = Some(harness_orchestrate::RunState::start(
                workflow,
                &format!("sop-{}", crate::goal::now_ms()),
            )?);
            file.active = None;
            store.save_run(file)?;
        }
        let Some(mut run) = file.run.clone() else {
            return Ok(SopStep::Idle("没有进行中的 SOP。`/sop run` 开始。".into()));
        };

        let mut trace: Vec<String> = Vec::new();
        let max_steps = run.nodes.len() * 4 + 8;
        'outer: for _ in 0..max_steps {
            match next_batch(&run) {
                Schedule::Done => {
                    run.status = RunStatus::Succeeded;
                    file.run = Some(run);
                    file.active = None;
                    store.save_run(file)?;
                    trace.push("全部节点完成".into());
                    return Ok(SopStep::Idle(format!(
                        "{}\n\n{}",
                        trace.join("\n"),
                        crate::sop::render(workflow, file.run.as_ref())
                    )));
                }
                Schedule::Failed => {
                    run.status = RunStatus::Failed;
                    file.run = Some(run);
                    file.active = None;
                    store.save_run(file)?;
                    trace.push("调度失败：没有可执行节点".into());
                    return Ok(SopStep::Idle(format!(
                        "{}\n\n{}",
                        trace.join("\n"),
                        crate::sop::render(workflow, file.run.as_ref())
                    )));
                }
                Schedule::WaitingHuman(ids) => {
                    file.run = Some(run);
                    store.save_run(file)?;
                    return Ok(SopStep::Idle(format!(
                        "{}\n⏸ 等待人工裁决：{}\n`/sop approve <id>` 或 `/sop reject <id>`",
                        trace.join("\n"),
                        ids.join(", ")
                    )));
                }
                Schedule::Start(ids) => {
                    for id in ids {
                        let Some(node) = run.snapshot.node(&id).cloned() else {
                            anyhow::bail!("SOP 快照里没有节点 {id}");
                        };
                        match &node.kind {
                            NodeKind::Script { command } | NodeKind::PreviewBuild { command } => {
                                run.begin_node(&id)?;
                                match crate::sop::run_script(&self.workspace, command) {
                                    Ok(out) => {
                                        run.succeed_node(&id);
                                        trace.push(format!(
                                            "✓ {}{}",
                                            node.name,
                                            if out.is_empty() {
                                                String::new()
                                            } else {
                                                format!("：{}", out.replace('\n', " / "))
                                            }
                                        ));
                                    }
                                    Err(error) => {
                                        let action = run.fail_node(&id, &error.to_string())?;
                                        trace.push(format!("✗ {}：{error}", node.name));
                                        match action {
                                            FailureAction::Abort | FailureAction::AskHuman => {
                                                if action == FailureAction::Abort {
                                                    run.status = RunStatus::Failed;
                                                }
                                                file.run = Some(run);
                                                file.active = None;
                                                store.save_run(file)?;
                                                return Ok(SopStep::Idle(format!(
                                                    "{}\n\n{}",
                                                    trace.join("\n"),
                                                    crate::sop::render(workflow, file.run.as_ref())
                                                )));
                                            }
                                            _ => {
                                                file.run = Some(run.clone());
                                                store.save_run(file)?;
                                                continue 'outer;
                                            }
                                        }
                                    }
                                }
                            }
                            NodeKind::Agent { role } => {
                                run.begin_node(&id)?;
                                file.run = Some(run.clone());
                                file.active = Some(id.clone());
                                store.save_run(file)?;
                                trace.push(format!("▶ {}（{}）交给 agent", node.name, role));
                                let prompt = crate::sop::agent_prompt(workflow, &node, role);
                                return match self.handle(
                                    "Prompt",
                                    json!({ "text": prompt, "sop_continuation": true }),
                                ) {
                                    Ok((_reply, events)) => Ok(SopStep::Turn {
                                        reply: format!(
                                            "{}\n\n{}",
                                            trace.join("\n"),
                                            crate::sop::render(workflow, file.run.as_ref())
                                        ),
                                        events,
                                    }),
                                    Err(error) => {
                                        let _ = run.fail_node(&id, &error.to_string());
                                        file.run = Some(run);
                                        file.active = None;
                                        store.save_run(file)?;
                                        Err(error).context("SOP agent 回合未能启动")
                                    }
                                };
                            }
                            NodeKind::HumanGate { ask } => {
                                run.wait_human(&id)?;
                                file.run = Some(run);
                                store.save_run(file)?;
                                return Ok(SopStep::Idle(format!(
                                    "{}\n⏸ 等待人工裁决：{}「{}」\n`/sop approve {}` 或 `/sop reject {}`",
                                    trace.join("\n"),
                                    node.name,
                                    ask,
                                    id,
                                    id
                                )));
                            }
                            NodeKind::SubSop { workflow_id } => {
                                let error = format!("子流程 {workflow_id} 尚未接入桌面入口");
                                let action = run.fail_node(&id, &error)?;
                                trace.push(format!("✗ {}：{error}", node.name));
                                if action == FailureAction::Abort {
                                    run.status = RunStatus::Failed;
                                }
                                file.run = Some(run);
                                file.active = None;
                                store.save_run(file)?;
                                return Ok(SopStep::Idle(format!(
                                    "{}\n\n{}",
                                    trace.join("\n"),
                                    crate::sop::render(workflow, file.run.as_ref())
                                )));
                            }
                        }
                    }
                }
            }
        }
        file.run = Some(run);
        store.save_run(file)?;
        Ok(SopStep::Idle(format!(
            "{}\n调度步数超限，已停下（可能存在打回死循环）。",
            trace.join("\n")
        )))
    }

    /// 回合结束后回写 SOP 节点。
    ///
    /// 归因只认标记：`SOP_NODE_COMPLETE` / `SOP_NODE_FAILED`。回合正常结束但
    /// 没有标记时按成功处理——否则一个健忘的模型会把整个流程卡死在 Running。
    pub fn sop_auto_continue(&mut self) -> Result<Option<Vec<UiEvent>>> {
        let store = self.sop_store();
        let mut file = store.load_run()?;
        let Some(active) = file.active.clone() else {
            return Ok(None);
        };
        let Some(mut run) = file.run.clone() else {
            file.active = None;
            store.save_run(&file)?;
            return Ok(None);
        };
        file.active = None;
        if self.last_assistant_text.contains(crate::sop::FAILED_MARKER) {
            let action = run.fail_node(&active, "agent 报告 SOP_NODE_FAILED")?;
            if action == harness_orchestrate::FailureAction::Abort {
                run.status = harness_orchestrate::RunStatus::Failed;
            }
        } else {
            run.succeed_node(&active);
        }
        file.run = Some(run);
        store.save_run(&file)?;

        let Some(workflow) = store.load_workflow()? else {
            return Ok(Some(vec![
                UiEvent::new("turn_start", json!({})),
                UiEvent::new(
                    "text_delta",
                    json!({ "delta": "SOP 运行中 `sop.json` 被删除，已停止推进。" }),
                ),
                UiEvent::new("turn_end", json!({})),
            ]));
        };
        match self.sop_advance(&store, &workflow, &mut file, false)? {
            SopStep::Turn { events, .. } => Ok(Some(events)),
            SopStep::Idle(message) => Ok(Some(vec![
                UiEvent::new("turn_start", json!({})),
                UiEvent::new("text_delta", json!({ "delta": message })),
                UiEvent::new("turn_end", json!({})),
            ])),
        }
    }

    /// Called by the Orbit loop after a turn closes. Returns the next turn's
    /// events when the goal is still active, or `None` when it should stop.
    pub fn goal_auto_continue(&mut self) -> Result<Option<Vec<UiEvent>>> {
        let store = self.goal_store();
        let Some(mut goal) = store.load()? else {
            return Ok(None);
        };
        if self.last_assistant_text.contains("GOAL_COMPLETE") {
            goal.status = GoalStatus::Complete;
            goal.updated_at_ms = crate::goal::now_ms();
            store.save(&goal)?;
            return Ok(None);
        }
        if self.last_assistant_text.contains("GOAL_BLOCKED") {
            goal.status = GoalStatus::Blocked;
            goal.updated_at_ms = crate::goal::now_ms();
            store.save(&goal)?;
            return Ok(None);
        }
        if !goal.can_continue() {
            return Ok(None);
        }
        goal.auto_turns += 1;
        goal.updated_at_ms = crate::goal::now_ms();
        store.save(&goal)?;
        let prompt = format!(
            "[目标模式 {}/{}] 目标：{}\n继续推进，不要停在解释上。只有目标完全达成才结束；\
             结束时在最后一行单独写 GOAL_COMPLETE。若被外部条件卡住，在最后一行写 GOAL_BLOCKED 并说明原因。",
            goal.auto_turns, goal.max_auto_turns, goal.objective
        );
        let (_reply, events) = self.handle(
            "Prompt",
            json!({ "text": prompt, "goal_continuation": true }),
        )?;
        Ok(Some(events))
    }

    /// Enable the interactive approval bar. Only the Orbit compat channel has
    /// one; every other caller gets an honest denial instead of a silent allow.
    pub fn set_ui_approvals(&mut self, enabled: bool) {
        self.ui_approvals = enabled;
    }

    #[cfg(test)]
    fn set_access_override(&mut self, mode: permission::AccessMode) {
        self.access_override = Some(mode);
    }

    fn access_mode(&self) -> permission::AccessMode {
        self.access_override.unwrap_or_else(permission::current)
    }

    /// Handshake. The shipped app-server answers everything with "Not initialized"
    /// until `initialize` carries `clientInfo`, and its capability endpoints are
    /// the only truthful description of what this build can do.
    pub fn prepare(&mut self) -> Result<()> {
        let version = env!("CARGO_PKG_VERSION");
        self.engine.request(
            "initialize",
            json!({ "clientInfo": { "name": "harnessd", "version": version } }),
        )?;

        let mut methods = std::collections::BTreeSet::new();
        for probe in [
            "app/capabilities",
            "thread/capabilities",
            "prompt/capabilities",
        ] {
            let Ok(v) = self.engine.request(probe, json!({})) else {
                continue;
            };
            if let Some(list) = v.get("methods").and_then(Value::as_array) {
                for m in list.iter().filter_map(Value::as_str) {
                    methods.insert(m.to_string());
                }
            }
            if let Some(tf) = v.get("tool_free_turns").and_then(Value::as_bool) {
                self.state.caps.tool_free = tf;
            }
            if let Some(fa) = v.get("full_api_entrypoint").and_then(Value::as_str) {
                self.state.caps.full_api = Some(fa.to_string());
            }
        }
        // 兜底用"这条传输自己能路由的"，不是靠引擎探测（探测经常全失败）。
        match self.engine.supported_methods() {
            Some(list) => {
                for m in list {
                    methods.insert((*m).to_string());
                }
            }
            None => {
                for m in ["thread/start", "thread/read", "app/models"] {
                    methods.insert(m.to_string());
                }
            }
        }
        // 能力集**永远**收敛到"本传输真能路由的"，不管探测成没成。
        //
        // 这里踩过一个连环坑，值得记下来：
        //   1. 引擎没有 `/v1/prompt/capabilities` 这个端点，探测三个全失败；
        //   2. 以前整块写在 `if !methods.is_empty()` 里，所以探测失败时
        //      `caps.methods` 保持**空**；
        //   3. 而 `has()` 把空集解释成"什么都能做"（is_empty() || contains），
        //      于是 `GetCommands` 挑中了 `prompt/capabilities` 去调，
        //      得到 "'prompt/capabilities' is not mapped on the HTTP transport"，
        //      界面上是一整条红：`Get commands 失败`。
        // 空集意味着"不知道"，不该意味着"全都能"。至少要把我们确定支持的那些填进去。
        let before = methods.len();
        methods.retain(|m| self.engine.supports(m));
        if methods.len() != before {
            eprintln!(
                "capabilities: 丢弃 {} 个本传输路由不了的方法",
                before - methods.len()
            );
        }
        self.state.caps.methods = methods;
        self.pump()?;
        Ok(())
    }

    /// One orbit command in, one reply plus any events the engine produced.
    pub fn handle(&mut self, cmd: &str, mut params: Value) -> Result<(Value, Vec<UiEvent>)> {
        // Goal commands are answered by the supervisor itself. Keeping them on
        // the prompt path means the existing composer, transcript, and slash
        // menu all work unchanged.
        if cmd == "Prompt" {
            if let Some(text) = params
                .get("text")
                .or_else(|| params.get("message"))
                .and_then(Value::as_str)
            {
                if text.trim_start().starts_with("/goal") {
                    return self.handle_goal_command(text);
                }
                if text.trim_start().starts_with("/resolve") {
                    return self.handle_resolve_command(text);
                }
                if text.trim_start().starts_with("/sop") {
                    return self.handle_sop_command(text);
                }
                // L5: invariant 5 says a side effect that may or may not have
                // happened is never replayed. Starting a new turn while one is
                // unresolved is exactly a replay, so refuse it *and* name the
                // two commands that clear it.
                let goal_continuation = params
                    .get("goal_continuation")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !goal_continuation {
                    if let Some(blocked) = self.log.project().blocked() {
                        return Ok(Self::goal_reply(
                            format!(
                                "有未决副作用，已阻止新回合：{} / {}。用 `/resolve retry` 或 `/resolve done` 裁决。",
                                blocked.tool, blocked.call_id
                            ),
                            None,
                        ));
                    }
                }
            }
        }
        // Session file management is I/O, so it lives here rather than in the
        // pure `mapping` table. Orbit only knows how to resume a session by
        // path (`switch_session.sessionPath`), and a harness without a
        // `sessionFile` in `get_state` can never enter that path.
        match cmd {
            "NewSession" => return self.new_session(),
            "SwitchSession" => return self.switch_session(&params),
            // `GetMessages` is the transcript orbit paints, and the session
            // file is its authoritative copy (the engine's `thread/read`
            // returns a different item shape). `GetEntries` stays on the
            // engine path: it is the append-order/entry-id cursor used by
            // fork, and the engine is the only thing that assigns those ids.
            "GetMessages" | "GetForkMessages" if self.state.session_file.is_some() => {
                let messages = session::read_messages(
                    self.state
                        .session_file
                        .as_ref()
                        .expect("guarded by is_some"),
                )?;
                return Ok(match cmd {
                    "GetMessages" => (json!({ "messages": messages }), Vec::new()),
                    _ => {
                        let users: Vec<Value> = messages
                            .into_iter()
                            .filter(|m| m.get("role").and_then(Value::as_str) == Some("user"))
                            .collect();
                        (json!({ "messages": users }), Vec::new())
                    }
                });
            }
            _ => {}
        }

        let goal_continuation = params
            .get("goal_continuation")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let user_prompt_text = if cmd == "Prompt" && !goal_continuation {
            params
                .get("text")
                .or_else(|| params.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            None
        };

        // A prompt is the first thing that makes a session real. Create the
        // file *before* the engine runs so the reply can already carry
        // `sessionFile`, and so a slow/failed engine still leaves an auditable
        // header rather than an invisible conversation.
        if cmd == "Prompt" {
            self.ensure_session()?;
            // L4: recall project memory as the *first user message*, never as
            // the system prompt.
            //
            // Codewhale treats `system_prompt` as an override: setting it
            // discards its complete coding prompt, AGENTS.md, skills and native
            // memory assembly (`runtime_threads/manager.rs` →
            // `synced_system_prompt`). That is both a correctness bug and a
            // cache bug: every thread would pin a different tiny prefix.
            //
            // The store is `<workspace>/.harness/memory.json`, i.e. inside the
            // project (never the home dir), so it travels with the repo. The
            // block is paid once on the thread's first turn; afterwards it is
            // ordinary history and the stable system/tools prefix can be reused.
            if self.state.thread_id.is_none() {
                if let Some(text) = user_prompt_text.as_deref() {
                    if let Some(block) = crate::memory::recall_block(&self.workspace, text) {
                        let combined = format!("{block}\n\n{text}");
                        for key in ["text", "message"] {
                            if params.get(key).and_then(Value::as_str).is_some() {
                                params[key] = json!(combined);
                            }
                        }
                    }
                }
            }
        }

        match map(cmd, &params, &mut self.state) {
            Action::Local { mut reply } => {
                // L5: make the uncertain receipt visible where the UI already
                // asks for state. The desktop has no resolver yet, so this is
                // deliberately informational rather than a hard gate that
                // would strand the user with no way to answer.
                if cmd == "GetState" {
                    if let Some(blocked) = self.log.project().blocked() {
                        reply["blocked"] = json!({
                            "call_id": blocked.call_id,
                            "tool": blocked.tool,
                            "status": blocked.status,
                        });
                    } else {
                        reply["blocked"] = Value::Null;
                    }
                    // Goal mode is project state; expose it where the UI
                    // already polls (GetState) rather than adding a poller.
                    reply["goal"] = match self.goal_store().load()? {
                        Some(goal) => goal.to_json(),
                        None => Value::Null,
                    };
                }
                Ok((reply, Vec::new()))
            }
            Action::Unsupported { reason } => bail!("{reason}"),
            Action::Call { method, params } => {
                // A turn starts on either dialect: codex-style `turn/start` or the
                // native `prompt/run`. Missing this line means the log has a turn
                // that never opened — the projection would then be wrong.
                if method == "turn/start" || method.starts_with("prompt/") {
                    self.guards.begin_turn();
                    self.text_buffer.clear();
                    self.last_assistant_text.clear();
                    self.reasoning_buffer.clear();
                    self.tool_seen.clear();
                    self.state.is_streaming = true;
                    self.log
                        .append("turn.start", json!({ "thread": self.state.thread_id }))?;
                    self.plugins
                        .broadcast("turn.start", json!({ "thread": self.state.thread_id }));
                }
                let mut reply = self.engine.request(&method, params)?;

                // The drain must know which turn it is waiting for. Without
                // this, a replayed `turn.completed` from the previous turn
                // looks terminal for the new one.
                if matches!(
                    method.as_str(),
                    "prompt/run" | "prompt/request" | "turn/start"
                ) {
                    if let Some(turn) = reply_turn_id(&reply) {
                        self.state.active_turn = Some(turn);
                    }
                }

                // 哪些方法会让「当前线程」变。
                //
                // 以前这里只认 `thread/start`，注释还写着"新线程 id 只会在这里出现"。
                // 那句话是错的：`thread/fork` 也创建线程。
                //
                // 踩过的后果——fork 之后出现**两个真相**：
                //   - http_engine 自己把 thread_id 换成新线程（回合发到新线程）
                //   - Supervisor 的 state.thread_id 还是旧线程（get_entries 读旧线程）
                // 于是「在新线程上跑的回合，读回来的历史是旧线程的」。
                // get_entries / get_messages / 再次 fork / set_session_name 全都读错线程。
                // 这条只能靠真引擎探针抓：单测里 mock 不区分线程。
                if matches!(
                    method.as_str(),
                    "thread/start" | "thread/fork" | "thread/resume"
                ) {
                    // Two dialects: stdio nests the id under `thread`, the HTTP
                    // runtime returns the thread object at the top level.
                    if let Some(id) = reply
                        .pointer("/thread/id")
                        .or_else(|| reply.get("threadId"))
                        .or_else(|| reply.get("id"))
                        .and_then(Value::as_str)
                    {
                        self.state.thread_id = Some(id.to_string());
                        self.state.active_turn = None;
                        // Persist the engine thread id in the session header so
                        // a cold switch (new harnessd process, same file) can
                        // resume the right thread instead of starting blank.
                        self.sync_thread_header()?;
                    }
                }
                // Model labels: the thread reply is the only place the engine
                // tells us what it actually routed to. `get_state` needs the
                // nested shape orbit reads.
                if let Some(model) = reply.get("model").and_then(Value::as_str) {
                    self.state.model = Some(model.to_string());
                    self.state.model_name = Some(model.to_string());
                }
                if let Some(provider) = reply.get("model_provider").and_then(Value::as_str) {
                    self.state.model_provider = Some(provider.to_string());
                }
                // A prompt stashed while the thread was being created runs now,
                // and its thread id is the one the caller gets back.
                if let Some(text) = self.state.pending_prompt.take() {
                    if self.state.thread_id.is_none() {
                        // Never swallow a prompt because a thread id went missing.
                        anyhow::bail!("engine created no thread id; prompt not sent: {text:?}");
                    }
                    if let Some(thread) = self.state.thread_id.clone() {
                        self.guards.begin_turn();
                        // 首个 Prompt 走的是「先建线程、再补发 prompt/run」：
                        // 这一跳发生在 `handle()` 内部，`map()` 那条
                        // `is_streaming = true` 的分支根本没经过。漏掉这一行，
                        // 调用方（`main.rs` 的 drain 判据）就认为"没有回合"，
                        // 于是不读事件——引擎 5 秒跑完，界面 180 秒超时。
                        self.state.is_streaming = true;
                        self.text_buffer.clear();
                        self.last_assistant_text.clear();
                        self.log.append("turn.start", json!({ "thread": thread }))?;
                        self.plugins
                            .broadcast("turn.start", json!({ "thread": thread }));
                        let mut params =
                            json!({ "prompt": text, "thread_id": thread, "allowed_tools": [] });
                        if let Some(m) = self.state.model.clone() {
                            params["model"] = json!(m);
                        }
                        let out = self.engine.request("prompt/run", params)?;
                        if let Some(turn) = reply_turn_id(&out) {
                            self.state.active_turn = Some(turn);
                        }
                        reply = json!({
                            "thread": { "id": thread },
                            "output": out.get("output"),
                            "model": out.get("model"),
                            // 回合 id 必须带着，否则上层判据（见下方 `accepted`）
                            // 拿不到证据，会把好回合误判成"被拒"。
                            "turn_id": out.get("turn_id"),
                        });
                    }
                }
                // The first prompt is wrapped above from the `prompt/run`
                // reply, so the model is only visible here (the thread/start
                // reply has none). Refresh again after the wrapper.
                if let Some(model) = reply.get("model").and_then(Value::as_str) {
                    self.state.model = Some(model.to_string());
                    self.state.model_name = Some(model.to_string());
                }
                if let Some(provider) = reply.get("model_provider").and_then(Value::as_str) {
                    self.state.model_provider = Some(provider.to_string());
                }
                // Record the user message *before* draining the engine: the
                // drain can already contain the assistant's `item/completed`,
                // and appending after it would write the conversation inside
                // out (assistant before user).
                let mut session_events = Vec::new();
                if let Some(text) = user_prompt_text {
                    if let Err(error) = self.record_message("user", &text) {
                        // The projection failed; the turn is already running.
                        // Surface it instead of pretending the session saved.
                        eprintln!("session write failed (user message): {error}");
                        session_events.push(UiEvent::new(
                            "session_error",
                            json!({ "role": "user", "error": error.to_string() }),
                        ));
                    }
                }

                let mut events = self.pump()?;
                events.extend(session_events);
                // 引擎可能**根本没跑这一轮**（上一轮还没结束、或者它自己拒了）。
                // 判据：既没有 output，也没有任何回合事件。这种情况必须报错——
                // 回 success 会让 orbit 以为消息发出去了，而它静默消失了。
                // 这不是假想：连续发 4 条 prompt 时只有第 1 条真的跑了，另外 3 条
                // 都拿到了 `{"output": null}` + `success: true`。
                // 判"引擎到底接没接这一轮"，唯一可靠的同步证据是**回合 id**。
                //
                // HTTP 上 `POST /turns` 成功就带 `turn_id`；被拒（上一轮还没结束、
                // 线程状态不对）则没有。stdout 方言同理，`prompt/run` 成功会带
                // `output` 或回合事件。
                //
                // 不能用 `turn.start`：那一行是**我们自己**在发请求前写的，永远在——
                // 用它判断"引擎跑没跑"等于自己给自己作证。
                // 也不能用"这一瞬间 pump 到了什么"：HTTP 回合是异步的，
                // 201 返回时引擎还没产出事件，那一瞬间永远是空的。
                // （踩过：第 1 回合正常，第 2 回合被这条误判成"被拒"。）
                let accepted = reply
                    .pointer("/turn/turn_id")
                    .or_else(|| reply.pointer("/turn/id"))
                    .or_else(|| reply.get("turn_id"))
                    .and_then(Value::as_str)
                    .is_some()
                    || reply.get("output").map(|v| !v.is_null()).unwrap_or(false)
                    || reply.get("model").is_some();
                if (method == "prompt/run" || method == "prompt/request" || method == "turn/start")
                    && !accepted
                {
                    anyhow::bail!(
                        "engine rejected this turn: no turn id, no output (prompt dropped)"
                    );
                }
                Ok((reply, events))
            }
        }
    }

    /// Create the pi-compatible session file on first use.
    fn ensure_session(&mut self) -> Result<()> {
        if self.state.session_file.is_some() {
            return Ok(());
        }
        let workspace = std::env::current_dir()?;
        let created = session::create_session(&workspace, self.state.thread_id.as_deref())?;
        self.state.session_file = Some(created.path);
        self.state.session_id = Some(created.id);
        Ok(())
    }

    fn sync_thread_header(&mut self) -> Result<()> {
        if let (Some(path), Some(thread)) = (&self.state.session_file, &self.state.thread_id) {
            session::set_thread_id(path, thread)?;
        }
        Ok(())
    }

    fn record_message(&self, role: &str, text: &str) -> Result<()> {
        let Some(path) = &self.state.session_file else {
            return Ok(());
        };
        session::append_message(path, role, text)?;
        Ok(())
    }

    fn new_session(&mut self) -> Result<(Value, Vec<UiEvent>)> {
        self.state.thread_id = None;
        self.state.pending_prompt = None;
        self.state.session_name = None;
        self.state.is_streaming = false;

        let workspace = std::env::current_dir()?;
        let created = session::create_session(&workspace, None)?;
        self.state.session_file = Some(created.path.clone());
        self.state.session_id = Some(created.id.clone());

        Ok((
            json!({
                "session": Value::Null,
                "sessionId": created.id,
                "sessionFile": created.path.to_string_lossy(),
            }),
            Vec::new(),
        ))
    }

    fn switch_session(&mut self, params: &Value) -> Result<(Value, Vec<UiEvent>)> {
        let path = params
            .get("sessionPath")
            .or_else(|| params.get("sessionFile"))
            .or_else(|| params.get("sessionId"))
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("SwitchSession needs a sessionPath"))?;

        // Older callers (and the mapping tests) address a session by engine
        // thread id. Orbit itself always sends an absolute file path. Keep
        // both shapes working instead of silently treating `thr_…` as a file.
        if !std::path::Path::new(path).is_file() && !path.contains('/') {
            if self.state.caps.has("thread/resume") {
                let reply = self
                    .engine
                    .request("thread/resume", json!({ "threadId": path }))?;
                self.state.thread_id = reply
                    .pointer("/thread/id")
                    .or_else(|| reply.get("threadId"))
                    .or_else(|| reply.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| Some(path.to_string()));
                self.state.pending_prompt = None;
                self.state.is_streaming = false;
                return Ok((
                    json!({ "sessionId": path, "thread": self.state.thread_id }),
                    Vec::new(),
                ));
            }
        }

        let path = std::path::PathBuf::from(path);
        if !path.is_file() {
            bail!("session file does not exist: {}", path.display());
        }

        let header = session::read_header(&path)?;
        let messages = session::read_messages(&path)?;
        let thread = header
            .get("threadId")
            .and_then(Value::as_str)
            .map(str::to_string);

        self.state.session_file = Some(path.clone());
        self.state.session_id = header.get("id").and_then(Value::as_str).map(str::to_string);
        self.state.session_name = header
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string);
        self.state.pending_prompt = None;
        self.state.is_streaming = false;
        self.state.thread_id = None;

        // A dead engine thread (engine restarted, thread archived) must not
        // make the session unopenable. The file still has the history; the
        // next prompt starts a new thread and the header is updated.
        if let Some(thread) = thread {
            if self.state.caps.has("thread/resume") {
                match self
                    .engine
                    .request("thread/resume", json!({ "threadId": thread }))
                {
                    Ok(reply) => {
                        self.state.thread_id = reply
                            .pointer("/thread/id")
                            .or_else(|| reply.get("threadId"))
                            .or_else(|| reply.get("id"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .or(Some(thread));
                    }
                    Err(error) => {
                        eprintln!("thread/resume failed for {thread}: {error}");
                    }
                }
            } else {
                self.state.thread_id = Some(thread);
            }
        }

        Ok((
            json!({
                "sessionId": self.state.session_id,
                "sessionFile": path.to_string_lossy(),
                "messages": messages,
            }),
            Vec::new(),
        ))
    }

    /// Drain engine output: apply guards, steer, cache advice, and log facts.
    pub fn pump(&mut self) -> Result<Vec<UiEvent>> {
        let frames = self.engine.notifications();
        let mut events = Vec::new();
        for frame in frames {
            match frame.kind() {
                Kind::Request => {
                    if let Some((id, resp)) = self.on_reverse_request(frame)? {
                        self.engine.respond(id, resp)?;
                    }
                }
                _ => {
                    let turn_id = frame.turn_id.clone();
                    if let Some(method) = frame.method.clone() {
                        let mut produced =
                            self.on_notification(&method, frame.params.unwrap_or(Value::Null))?;
                        for event in &mut produced {
                            event.turn_id = turn_id.clone();
                        }
                        events.extend(produced);
                    }
                }
            }
        }
        events.append(&mut self.ui_outbox);
        Ok(events)
    }

    /// Guard veto lives here. codewhale blocks on our answer, so a `deny` here is
    /// a real refusal, not advice the model can ignore.
    fn on_reverse_request(&mut self, frame: Frame) -> Result<Option<(u64, Value)>> {
        let method = frame.method.clone().unwrap_or_default();
        let params = frame.params.clone().unwrap_or(Value::Null);
        let tool = tool_name(&params, &method);
        let args = params.to_string();

        // 插件可以先于守卫一票否决（S4 的验收：插件 deny 一条命令，内核记录并继续）。
        // 插件只在「引擎愿意问」的那一刻有发言权——它的位置是审批通道，不是命令行。
        // 插件要有话可说，就得看到**命令本身**，不是整个参数 JSON。
        let command = params
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or(args.as_str());
        if let Some(Ok(v)) = self
            .plugins
            .call_tool("policy.check", json!({ "tool": tool, "command": command }))
        {
            // SDK 把工具返回值包在 `content` 里（`{"content": {...}}`），
            // 两种形状都认，免得插件作者被包装层坑一次。
            let verdict = v.get("content").unwrap_or(&v);
            let denied = verdict.get("decision").and_then(Value::as_str) == Some("deny")
                || verdict.get("allow").and_then(Value::as_bool) == Some(false);
            if denied {
                let reason = verdict
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("plugin denied this command")
                    .to_string();
                self.denials += 1;
                self.log.append(
                    "guard.deny",
                    json!({ "tool": tool, "reason": reason, "source": "plugin", "digest": digest(&args) }),
                )?;
                self.plugins.broadcast(
                    "guard.deny",
                    json!({ "tool": tool, "reason": reason, "source": "plugin" }),
                );
                return Ok(Some((
                    frame.id.unwrap_or(0),
                    json!({ "decision": "decline" }),
                )));
            }
        }

        let verdict = self.guards.before(&tool, &args);
        let decision = match verdict {
            Verdict::Deny(reason) => {
                self.denials += 1;
                self.log.append(
                    "guard.deny",
                    json!({ "tool": tool, "reason": reason, "digest": digest(&args) }),
                )?;
                self.plugins
                    .broadcast("guard.deny", json!({ "tool": tool, "reason": reason }));
                // Wire vocabulary is `accept` / `decline` / `cancel`, not approved/denied.
                json!({ "decision": "decline" })
            }
            Verdict::AllowWithNote(note) => {
                if let Some(engine_id) = frame.id {
                    if self.access_mode().needs_ui_approval(&tool) {
                        self.ask_ui(engine_id, &tool, command);
                        return Ok(None);
                    }
                }
                self.approvals += 1;
                self.plugins
                    .broadcast("tool.pre", json!({ "tool": tool, "note": note }));
                // The note goes to the UI, not the wire: the engine's response
                // struct carries `decision` only.
                json!({ "decision": "accept" })
            }
            Verdict::Allow => {
                if let Some(engine_id) = frame.id {
                    if self.access_mode().needs_ui_approval(&tool) {
                        self.ask_ui(engine_id, &tool, command);
                        return Ok(None);
                    }
                }
                self.approvals += 1;
                self.plugins.broadcast("tool.pre", json!({ "tool": tool }));
                json!({ "decision": "accept" })
            }
            Verdict::Stop(_) => {
                self.approvals += 1;
                self.plugins.broadcast("tool.pre", json!({ "tool": tool }));
                json!({ "decision": "cancel" })
            }
        };
        Ok(frame.id.map(|id| (id, decision)))
    }

    /// Turn a guard-approved tool call into an Orbit approval-bar request.
    ///
    /// The engine is already blocked on this frame id. We deliberately do not
    /// answer it here: `answer_ui` sends the real decision after the human
    /// clicks. If this channel has no UI, denying is the only honest answer —
    /// accepting would mean the backend did something the user never saw.
    fn ask_ui(&mut self, engine_id: u64, tool: &str, command: &str) {
        if !self.ui_approvals {
            self.denials += 1;
            let reason = "no approval UI on this channel; refusing in supervised mode";
            let _ = self.log.append(
                "guard.deny",
                json!({ "tool": tool, "reason": reason, "source": "permission" }),
            );
            let _ = self
                .engine
                .respond(engine_id, json!({ "decision": "decline" }));
            return;
        }
        let request_id = format!("hiq-approval-{engine_id}");
        let detail = if command.trim().is_empty() {
            tool.to_string()
        } else {
            command.lines().next().unwrap_or(command).to_string()
        };
        self.pending_ui.insert(
            request_id.clone(),
            PendingUiApproval {
                engine_id,
                tool: tool.to_string(),
                command: command.to_string(),
            },
        );
        self.ui_outbox.push(UiEvent::new(
            "extension_ui_request",
            json!({
                "type": "extension_ui_request",
                "id": request_id,
                "method": "select",
                // The prefix is Orbit's marker for its inline approval bar;
                // the tab separates tool from detail (see dialog.rs).
                "title": format!("[orbit-guard] {tool}\t{detail}"),
                "options": ["Allow once", "Deny"],
            }),
        ));
    }

    /// Answer a pending approval-bar request. Returns false when the id is not
    /// ours (e.g. a late response for a session that already moved on).
    pub fn answer_ui(&mut self, request_id: &str, response: &Value) -> Result<bool> {
        let Some(pending) = self.pending_ui.remove(request_id) else {
            return Ok(false);
        };
        let cancelled = response
            .get("cancelled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let allow = if cancelled {
            false
        } else if let Some(confirmed) = response.get("confirmed").and_then(Value::as_bool) {
            confirmed
        } else {
            let value = response
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            value.contains("allow") || value.contains("yes") || value.contains("approve")
        };
        let decision = if allow { "accept" } else { "decline" };
        if allow {
            self.approvals += 1;
            self.plugins
                .broadcast("tool.pre", json!({ "tool": pending.tool, "source": "ui" }));
        } else {
            self.denials += 1;
            self.log.append(
                "guard.deny",
                json!({
                    "tool": pending.tool,
                    "reason": "user declined",
                    "source": "ui",
                    "digest": digest(&pending.command),
                }),
            )?;
            self.plugins.broadcast(
                "guard.deny",
                json!({ "tool": pending.tool, "reason": "user declined", "source": "ui" }),
            );
        }
        self.engine
            .respond(pending.engine_id, json!({ "decision": decision }))?;
        Ok(true)
    }

    fn on_notification(&mut self, method: &str, params: Value) -> Result<Vec<UiEvent>> {
        let mut out = vec![UiEvent::new(ui_kind_for(method), params.clone())];

        // A resumed thread may already be mid-turn. Its `turn.started` is the
        // only event that names the turn before deltas arrive.
        if method == "turn/started" {
            if let Some(turn) = params
                .pointer("/turn/id")
                .or_else(|| params.get("turn_id"))
                .and_then(Value::as_str)
            {
                self.state.active_turn = Some(turn.to_string());
            }
        }

        // 工具调用如果按 item_start/item_end 走，UI 只会把它当成一条消息，
        // 看不到"在跑什么工具"。按 item 的种类再细分一次。
        if method == "item/started" || method == "item/completed" {
            if let Some(kind) = params.pointer("/item/kind").and_then(Value::as_str) {
                if kind == "tool_call" {
                    out[0].kind = if method == "item/started" {
                        "tool_start".into()
                    } else {
                        "tool_end".into()
                    };
                }
            }
        }

        match method {
            // 注意：增量**不必**在这里 push 事件。函数开头那句
            //   `let mut out = vec![UiEvent::new(ui_kind_for(method), params.clone())]`
            // 已经把它按 `text_delta` 逐条发出去了——流式本来就是通的。
            // 我一开始以为"不流式"是这里只攒不发，加了第二份 push，
            // 结果每条增量发两遍（单测立刻抓到 ["一","一","二","二"]）。
            // 真正让界面"像一次性蹦出来"的是缺 `agent_start`：
            // 界面不认识"有一轮在跑"，就把增量憋着，等结算再一起放。
            "item/agentMessage/delta" => {
                if let Some(d) = params.get("delta").and_then(Value::as_str) {
                    self.text_buffer.push_str(d);
                }
            }
            // 思考增量单独走一条线（方法名由 http_engine 按 `payload.kind` 分出来）。
            // 以前它和工具输出混在一个分支里，界面上"思考"根本不是思考。
            "item/agentReasoning/delta" => {
                if let Some(d) = params.get("delta").and_then(Value::as_str) {
                    self.reasoning_buffer.push_str(d);
                }
            }
            "item/completed" => {
                let item = params.get("item").cloned().unwrap_or(Value::Null);
                let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
                // 两种方言：stdio 把种类放在 `type`（agentMessage），
                // HTTP/SSE 放在 `kind`（agent_message）。
                //
                // 以前这里只看 `type`。后果不是"少个字段"，是**HTTP 路径下
                // 每一条 assistant 回答都不进日志**——而"日志是事实，其余都是
                // 投影"是这个内核的第一条原则。日志里没有的东西，回放、分叉、
                // 压缩、历史读回来全都没有。用户看到的就是：跑了一个命令，
                // 然后没有下文。
                let kind_field = item.get("kind").and_then(Value::as_str).unwrap_or_default();
                let is_agent_message = kind.contains("agentMessage")
                    || kind == "agent_message"
                    || kind_field.contains("agentMessage")
                    || kind_field == "agent_message";
                if is_agent_message {
                    let streamed = std::mem::take(&mut self.text_buffer);
                    // 有的 provider 不流式：一条 delta 都没有，只有 item 里的
                    // 成品文本。界面按 delta 渲染的话，这时一个字都不显示。
                    // 所以 delta 为空时，用 item.detail 补一条 text_delta 出去。
                    let detail = item
                        .get("detail")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let text = if streamed.trim().is_empty() {
                        if !detail.trim().is_empty() {
                            out.insert(0, UiEvent::new("text_delta", json!({ "delta": detail })));
                        }
                        detail
                    } else {
                        streamed
                    };
                    if !text.trim().is_empty() {
                        self.last_assistant_text = text.clone();
                        self.log
                            .append("message", json!({ "role": "assistant", "text": text }))?;
                        if let Err(error) = self.record_message("assistant", &text) {
                            eprintln!("session write failed (assistant message): {error}");
                            out.push(UiEvent::new(
                                "session_error",
                                json!({ "role": "assistant", "error": error.to_string() }),
                            ));
                        }
                    }
                }
                // 两种方言：stdio 的 item.type 是 commandExecution/mcpToolCall，
                // HTTP/SSE 的 item.kind 是 tool_call 且名字在 metadata.tool_name。
                // 只认前者会让 HTTP 跑分永远是 tools=0——指标看着绿，其实没量。
                let http_tool = item.get("kind").and_then(Value::as_str) == Some("tool_call");
                if kind.contains("commandExecution") || kind.contains("mcpToolCall") || http_tool {
                    let call_id = item
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_string();
                    let tool = item
                        .pointer("/metadata/tool_name")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("command").and_then(Value::as_str))
                        .unwrap_or(if http_tool { "tool" } else { kind })
                        .to_string();
                    let input = item
                        .pointer("/metadata/tool_input")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    // Rule 5 of the time-bus: an effect we did not observe is
                    // `uncertain` and blocks, it is never assumed to have happened.
                    let status = match item.get("status").and_then(Value::as_str) {
                        Some("completed") | Some("success") => "committed",
                        Some("failed") => "committed",
                        _ => "uncertain",
                    };
                    let signature = format!("{tool}\u{0}{input}");
                    let seen = self.tool_seen.entry(signature).or_insert(0);
                    *seen += 1;
                    let repeat = *seen > 1;
                    self.log.append(
                        "tool.call",
                        json!({
                            "call_id": call_id,
                            "tool": tool,
                            "status": status,
                            "repeat": repeat,
                            "digest": digest(&input),
                        }),
                    )?;
                    self.plugins
                        .broadcast("tool.post", json!({ "tool": tool, "status": status }));
                }
                // Steer releases at an item boundary, never mid-token.
                if let Some(msg) = self.steer.at_safe_point(SafePoint::ItemDone) {
                    if let Some(thread) = self.state.thread_id.clone() {
                        self.engine.request(
                            "turn/steer",
                            json!({ "threadId": thread, "input": [{ "type": "text", "text": msg }] }),
                        )?;
                        out.push(UiEvent::new("steer_sent", json!({ "text": msg })));
                    }
                }
            }
            "turn/completed" => {
                self.state.is_streaming = false;
                self.log.append("turn.end", json!({}))?;
                self.plugins.broadcast("turn.end", json!({}));
                // Follow-ups queued during the turn continue the conversation
                // instead of being silently dropped.
                if self.steer.has_follow_up() {
                    if let Some(msg) = self.steer.at_safe_point(SafePoint::TurnDone) {
                        if let Some(thread) = self.state.thread_id.clone() {
                            self.engine.request(
                                "turn/start",
                                json!({ "threadId": thread, "input": [{ "type": "text", "text": msg }] }),
                            )?;
                            out.push(UiEvent::new("follow_up_started", json!({ "text": msg })));
                        }
                    }
                }
            }
            "thread/tokenUsage/updated" | "usage" | "turn/usage" => {
                // 缓存命中率只能从引擎报的 usage 里量：input 与 cached。
                // 两种命名都认（stdio 驼峰，HTTP/SSE 蛇形）。
                // turn.usage 的形状是 {"usage": {...}}，老形状是平铺的；
                // 两种都认，否则缓存命中率永远是 null。
                let inner = params.get("usage").unwrap_or(&params);
                let input = inner
                    .get("input_tokens")
                    .or_else(|| inner.get("promptTokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let cached = inner
                    .get("cached_tokens")
                    .or_else(|| inner.get("cachedTokens"))
                    // 引擎对 DeepSeek 系报的是这个字段名（实测 turn.usage）。
                    .or_else(|| inner.get("prompt_cache_hit_tokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if input > 0 {
                    // 上下文用量：模型这一轮真正看到的 token 数。
                    // 界面读 GetSessionStats 的 contextUsage，没有这个值就只能显示
                    // "此会话尚未报告用量"。**必须放在这里**——按 UiEvent 的 kind
                    // 匹配是匹配不到的，收到的 method 是 `thread/tokenUsage/updated`。
                    self.state.context_tokens = Some(input as u64);
                    // 每次 usage 都留一条可归因记录：命中率、miss、线程、模型、
                    // 档位。没有这行，下次再把上游路由漂移误判成压缩问题时就
                    // 只能靠猜。`timebus.ndjson` 里 `kind="usage"` 即可查询。
                    let hit_rate = cached as f64 / input as f64;
                    self.log.append(
                        "usage",
                        json!({
                            "input_tokens": input,
                            "cached_tokens": cached,
                            "miss_tokens": input.saturating_sub(cached),
                            "hit_rate": hit_rate,
                            "thread": self.state.thread_id,
                            "model": self.state.model,
                            "effort": self.state.effort,
                        }),
                    )?;
                }
                // 用上面已经按方言解析好的值。**不要**在这里重新读驼峰键：
                // HTTP/SSE 报的是 `input_tokens`/`cached_tokens`，驼峰永远取不到，
                // 缓存守卫就会一直拿 0/0 判断（= 永远"没问题"），
                // `cache_freeze` 和 `compact.pre` 在 HTTP 上等于死路。
                // 这条和当年"HTTP 下 tools 永远是 0"是同一个病：命名不同 ≠ 没有数据。
                self.cache.observe(input, cached);
                match self.cache.advise() {
                    Advice::Ok => {}
                    Advice::FreezePrefix { reason } => {
                        out.push(UiEvent::new("cache_freeze", json!({ "reason": reason })));
                    }
                    Advice::CompactNow { reason } => {
                        if self.state.auto_compact {
                            if let Some(thread) = self.state.thread_id.clone() {
                                self.plugins
                                    .broadcast("compact.pre", json!({ "reason": reason }));
                                // 压缩请求**不能**用 `?`：这里正处在 SSE 事件流里，
                                // 一个失败的方法会中断整条流，`turn.completed` 就永远读不到，
                                // 回合在 timebus 里永远不闭合（实测就是这样：
                                //  timebus 只有 turn.start + usage 两条）。
                                // 压缩是建议，不是回合的一部分——失败要说出来，但别拖垮事件流。
                                // `thread/compact` is the method our HTTP
                                // transport and the engine both implement.
                                // `thread/compact/start` only exists in the
                                // old mock dialect, so using it meant auto
                                // compaction always failed on the desktop.
                                if let Err(e) = self.engine.request(
                                    "thread/compact",
                                    json!({ "threadId": thread, "reason": reason }),
                                ) {
                                    out.push(UiEvent::new(
                                        "compact_failed",
                                        json!({ "reason": reason, "error": e.to_string() }),
                                    ));
                                }
                            }
                        }
                        out.push(UiEvent::new(
                            "compact_requested",
                            json!({ "reason": reason }),
                        ));
                    }
                }
            }
            "thread/compacted" => {
                self.log.append("compact", json!({}))?;
                self.cache.after_compaction();
            }
            _ => {}
        }
        Ok(out)
    }

    pub fn stats(&self) -> Value {
        json!({
            "thread": self.state.thread_id,
            "approvals": self.approvals,
            "denials": self.denials,
            "guard": { "denials": self.guards.stats().0, "stops": self.guards.stats().1 },
            "steer": { "pending": self.steer.pending(), "released": self.steer.released() },
            "cache": { "hit_rate": self.cache.hit_rate() },
            "plugins": self.plugins.names(),
            "log": { "entries": self.log.entries().len(), "next_seq": self.log.next_seq() },
        })
    }
}

/// The engine identifies a pending action by `command` + `commandActions`, not by a
/// tool name. Map its vocabulary onto ours so the guards see the same words they
/// were written against. (`CommandAction` variants: read / listFiles / search /
/// unknown — crates/app-server-protocol/src/v2.rs:405.)
/// Engine dialects disagree on where a turn id lives. The HTTP transport
/// returns `{turn:{id}}` plus a top-level `turn_id`; stdio returns
/// `{turn_id}` or `{id}`. Read all of them once, so every prompt path records
/// the same active turn for the drain.
fn reply_turn_id(reply: &Value) -> Option<String> {
    reply
        .pointer("/turn/turn_id")
        .or_else(|| reply.pointer("/turn/id"))
        .or_else(|| reply.get("turn_id"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn tool_name(params: &Value, method: &str) -> String {
    if let Some(t) = params
        .get("tool")
        .or_else(|| params.get("toolName"))
        .and_then(Value::as_str)
    {
        return t.to_string();
    }
    if let Some(actions) = params.get("commandActions").and_then(Value::as_array) {
        if let Some(kind) = actions
            .first()
            .and_then(|a| a.get("type"))
            .and_then(Value::as_str)
        {
            return match kind {
                "listFiles" => "list_dir",
                "read" => "read_file",
                "search" => "grep",
                _ => "shell",
            }
            .to_string();
        }
    }
    if method.contains("fileChange") {
        return "apply_patch".to_string();
    }
    if params.get("command").is_some() || params.get("itemId").is_some() {
        return "shell".to_string();
    }
    "unknown".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::MockEngine;
    use serde_json::json;

    fn tmp_log(name: &str) -> Log {
        let mut p = std::env::temp_dir();
        p.push(format!("harnessd-srv-{name}-{}.ndjson", std::process::id()));
        let _ = std::fs::remove_file(&p);
        Log::open(p).unwrap()
    }

    fn tmp_workspace(name: &str) -> std::path::PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!(
            "harnessd-goal-{name}-{}-{}",
            std::process::id(),
            crate::goal::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn goal_command_persists_without_touching_the_engine() {
        let ws = tmp_workspace("cmd");
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("goal-cmd"), 128_000);
        sup.set_workspace(ws.clone());
        let before = sup.engine.calls().len();

        let (reply, events) = sup
            .handle("Prompt", json!({ "text": "/goal ship the desktop" }))
            .unwrap();

        assert_eq!(sup.engine.calls().len(), before, "goal is a local command");
        assert_eq!(reply["goal"]["status"], "active");
        assert_eq!(reply["goal"]["objective"], "ship the desktop");
        let kinds: Vec<_> = events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, vec!["turn_start", "text_delta", "turn_end"]);

        let stored = GoalStore::in_workspace(&ws).load().unwrap().unwrap();
        assert_eq!(stored.objective, "ship the desktop");
        assert_eq!(stored.status, GoalStatus::Active);
        std::fs::remove_dir_all(ws).ok();
    }

    #[test]
    fn goal_auto_continue_runs_until_complete_and_respects_the_ceiling() {
        let ws = tmp_workspace("auto");
        let session = crate::session::create_session_in(&ws.join("sessions"), &ws, None).unwrap();
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("goal-auto"), 128_000);
        sup.set_workspace(ws.clone());
        sup.state.session_file = Some(session.path);
        sup.state.session_id = Some(session.id);

        sup.handle("Prompt", json!({ "text": "/goal make it real" }))
            .unwrap();
        sup.goal_auto_continue().unwrap().expect("first turn");
        assert!(
            sup.engine.calls().iter().any(|c| c == "prompt/run"),
            "goal continuation must actually start an engine turn"
        );
        let goal = GoalStore::in_workspace(&ws).load().unwrap().unwrap();
        assert_eq!(goal.auto_turns, 1);

        // Simulate the agent's own completion marker on the next close.
        sup.last_assistant_text = "done\nGOAL_COMPLETE".into();
        assert!(sup.goal_auto_continue().unwrap().is_none());
        let goal = GoalStore::in_workspace(&ws).load().unwrap().unwrap();
        assert_eq!(goal.status, GoalStatus::Complete);

        // A non-complete goal stops at the configured ceiling.
        let mut goal = Goal::new("never ends", None);
        goal.max_auto_turns = 1;
        GoalStore::in_workspace(&ws).save(&goal).unwrap();
        sup.last_assistant_text.clear();
        assert!(sup.goal_auto_continue().unwrap().is_some());
        assert!(
            sup.goal_auto_continue().unwrap().is_none(),
            "the turn ceiling must stop auto-continuation"
        );
        std::fs::remove_dir_all(ws).ok();
    }

    fn write_sop(ws: &std::path::Path, workflow: Value) {
        let dir = ws.join(".harness");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("sop.json"),
            serde_json::to_string_pretty(&workflow).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn sop_runs_deterministic_nodes_without_the_engine() {
        let ws = tmp_workspace("sop-script");
        write_sop(
            &ws,
            json!({
                "id": "bt",
                "name": "构建并测试",
                "nodes": [
                    {"id": "build", "name": "构建", "kind": {"type": "script", "command": "echo built > out.txt"}},
                    {"id": "test", "name": "测试", "kind": {"type": "script", "command": "cat out.txt"}}
                ],
                "edges": [{"from": "build", "to": "test"}]
            }),
        );
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("sop-script"), 128_000);
        sup.set_workspace(ws.clone());
        let before = sup.engine.calls().len();

        let (reply, events) = sup.handle("Prompt", json!({ "text": "/sop run" })).unwrap();

        // 「No AI where AI is not needed」：确定性节点不该花模型回合。
        assert_eq!(sup.engine.calls().len(), before);
        let output = reply["output"].as_str().unwrap();
        assert!(output.contains("✓ 构建"), "{output}");
        assert!(output.contains("✓ 测试"), "{output}");
        assert_eq!(
            events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
            vec!["turn_start", "text_delta", "turn_end"]
        );
        let run = SopStore::in_workspace(&ws).load_run().unwrap().run.unwrap();
        assert_eq!(run.status, harness_orchestrate::RunStatus::Succeeded);
        assert_eq!(run.succeeded_count(), 2);
        assert_eq!(
            std::fs::read_to_string(ws.join("out.txt")).unwrap().trim(),
            "built"
        );
        std::fs::remove_dir_all(ws).ok();
    }

    #[test]
    fn sop_agent_node_dispatches_a_turn_then_advances_on_marker() {
        let ws = tmp_workspace("sop-agent");
        write_sop(
            &ws,
            json!({
                "id": "fix",
                "name": "修复并验证",
                "nodes": [
                    {"id": "locate", "name": "定位", "kind": {"type": "agent", "role": "debugger"}},
                    {"id": "verify", "name": "验证", "kind": {"type": "script", "command": "echo verified"}}
                ],
                "edges": [{"from": "locate", "to": "verify"}]
            }),
        );
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("sop-agent"), 128_000);
        sup.set_workspace(ws.clone());

        let (_reply, _events) = sup.handle("Prompt", json!({ "text": "/sop run" })).unwrap();
        // 首次 Prompt 先建线程，提示暂存在 pending_prompt，由引擎的
        // thread/started 通知触发真正的 prompt/run（生产路径在 pump 里）。
        let prompt = sup
            .state
            .pending_prompt
            .clone()
            .or_else(|| {
                sup.engine
                    .requests()
                    .iter()
                    .filter(|(m, _)| m.starts_with("prompt/"))
                    .filter_map(|(_, p)| {
                        p.get("prompt")
                            .or_else(|| p.get("text"))
                            .and_then(Value::as_str)
                    })
                    .find(|text| text.contains("SOP_NODE_COMPLETE"))
                    .map(str::to_string)
            })
            .expect("Agent 节点必须真的把节点提示交给引擎，而不是本地假装完成");
        assert!(prompt.contains("debugger"));
        assert_eq!(
            SopStore::in_workspace(&ws)
                .load_run()
                .unwrap()
                .active
                .as_deref(),
            Some("locate")
        );

        sup.last_assistant_text = "定位完成\nSOP_NODE_COMPLETE".into();
        let events = sup
            .sop_auto_continue()
            .unwrap()
            .expect("回合闭合后必须继续推进");
        assert!(!events.is_empty());
        let run = SopStore::in_workspace(&ws).load_run().unwrap().run.unwrap();
        assert_eq!(run.status, harness_orchestrate::RunStatus::Succeeded);
        assert_eq!(
            run.status_of("locate"),
            harness_orchestrate::NodeStatus::Succeeded
        );
        assert_eq!(
            run.status_of("verify"),
            harness_orchestrate::NodeStatus::Succeeded
        );
        std::fs::remove_dir_all(ws).ok();
    }

    #[test]
    fn sop_human_gate_waits_and_approve_releases_it() {
        let ws = tmp_workspace("sop-gate");
        write_sop(
            &ws,
            json!({
                "id": "review",
                "name": "评审",
                "nodes": [
                    {"id": "gate", "name": "评审", "kind": {"type": "human_gate", "ask": "改动可以吗？"}}
                ]
            }),
        );
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("sop-gate"), 128_000);
        sup.set_workspace(ws.clone());

        let (reply, _) = sup.handle("Prompt", json!({ "text": "/sop run" })).unwrap();
        assert!(reply["output"].as_str().unwrap().contains("等待人工裁决"));
        let run = SopStore::in_workspace(&ws).load_run().unwrap().run.unwrap();
        assert_eq!(
            run.status_of("gate"),
            harness_orchestrate::NodeStatus::WaitingHuman
        );

        let (reply, _) = sup
            .handle("Prompt", json!({ "text": "/sop approve gate" }))
            .unwrap();
        assert!(reply["output"].as_str().unwrap().contains("全部节点完成"));
        let run = SopStore::in_workspace(&ws).load_run().unwrap().run.unwrap();
        assert_eq!(run.status, harness_orchestrate::RunStatus::Succeeded);
        std::fs::remove_dir_all(ws).ok();
    }

    #[test]
    fn sop_without_a_workflow_file_says_so_and_touches_nothing() {
        let ws = tmp_workspace("sop-missing");
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("sop-missing"), 128_000);
        sup.set_workspace(ws.clone());
        let before = sup.engine.calls().len();

        let (reply, _) = sup.handle("Prompt", json!({ "text": "/sop run" })).unwrap();

        let output = reply["output"].as_str().unwrap();
        assert!(output.contains("sop.json"), "{output}");
        assert_eq!(sup.engine.calls().len(), before);
        assert!(!ws.join(".harness/sop-run.json").exists());
        std::fs::remove_dir_all(ws).ok();
    }

    #[test]
    fn blocked_side_effect_refuses_prompt_until_resolved_in_the_composer() {
        let mut log = tmp_log("blocked-gate");
        log.append(
            "tool.call",
            json!({ "call_id": "c9", "tool": "bash", "status": "uncertain" }),
        )
        .unwrap();
        let mut sup = Supervisor::new(MockEngine::default(), log, 128_000);
        let before = sup.engine.calls().len();

        let (reply, events) = sup.handle("Prompt", json!({ "text": "continue" })).unwrap();
        assert_eq!(
            sup.engine.calls().len(),
            before,
            "blocked prompt must not run"
        );
        assert!(
            reply["output"].as_str().unwrap_or("").contains("/resolve"),
            "reply must name the resolver: {reply}"
        );
        assert!(events.iter().any(|e| e.kind == "turn_end"));

        sup.handle("Prompt", json!({ "text": "/resolve retry" }))
            .unwrap();
        assert!(sup.log.project().blocked().is_none(), "retry must unblock");
        sup.handle("Prompt", json!({ "text": "continue" })).unwrap();
        assert!(
            sup.engine.calls().len() > before,
            "after resolution the turn may run"
        );
    }

    #[test]
    fn prompt_creates_thread_logs_turn_and_streams_text() {
        let mut engine = MockEngine::default();
        engine.emit("item/agentMessage/delta", json!({"delta":"hello"}));
        engine.emit(
            "item/completed",
            json!({"item":{"type":"agentMessage","id":"i1"}}),
        );
        engine.emit("turn/completed", json!({}));
        let log = tmp_log("prompt");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(engine, log, 128_000);

        let (_reply, events) = sup.handle("Prompt", json!({"text":"hi"})).unwrap();
        assert_eq!(sup.state.thread_id.as_deref(), Some("thr_mock"));
        assert!(events.iter().any(|e| e.kind == "turn_end"));
        assert!(sup.engine.responses().is_empty());

        let proj = sup.log.project();
        assert_eq!(proj.messages.len(), 1);
        assert_eq!(proj.messages[0]["text"], "hello");
        assert!(proj.receipts.is_empty());
        assert!(!proj.turn_open);

        // replay: same projection from disk, no writes
        let replayed = crate::timebus::Log::open(&path).unwrap().project();
        assert_eq!(replayed.messages, proj.messages);
        let _ = std::fs::remove_file(&path);
    }

    /// L4: a project with `.harness/memory.json` must get its recall block on
    /// the first user message; it must never replace the engine's system prompt.
    #[test]
    fn prompt_injects_project_memory_into_the_first_user_message() {
        let dir = std::env::temp_dir().join(format!("harnessd-mem-{}", std::process::id()));
        let harness_dir = dir.join(".harness");
        std::fs::create_dir_all(&harness_dir).unwrap();
        // Seed through the same store the CLI writes with, so the on-disk
        // shape is proven compatible rather than hand-rolled JSON.
        {
            let mut memory = harness_memory::project::ProjectMemory::open(&harness_dir).unwrap();
            assert!(memory.remember(
                harness_memory::MemoryKind::Decision,
                "deploy target is fly.io region hkg",
                &["project".into()],
            ));
        }

        let engine = MockEngine::default();
        let log = tmp_log("memory");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(engine, log, 128_000);
        sup.set_workspace(dir.clone());

        let _ = sup
            .handle("Prompt", json!({"text":"where do we deploy?"}))
            .unwrap();
        let (_, start) = sup
            .engine
            .requests()
            .iter()
            .find(|(method, _)| method == "thread/start")
            .expect("thread/start must reach the engine");
        assert!(
            start.get("system_prompt").is_none(),
            "memory must not become a system_prompt override: {start:?}"
        );
        let (_, params) = sup
            .engine
            .requests()
            .iter()
            .find(|(method, _)| method == "prompt/run")
            .expect("prompt must reach the engine");
        assert!(
            params.get("system_prompt").is_none(),
            "the deferred prompt must not carry a system_prompt either: {params:?}"
        );
        let prompt = params["prompt"]
            .as_str()
            .expect("prompt/run must carry the first user message");
        assert!(prompt.starts_with("[项目记忆]"), "got: {prompt}");
        assert!(prompt.contains("fly.io"), "got: {prompt}");
        assert!(prompt.ends_with("where do we deploy?"), "got: {prompt}");
        // The transcript must still show what the user typed, not the recall
        // block that was prepended only for the model.
        let session_file = sup.state.session_file.as_ref().expect("session file");
        let messages = crate::session::read_messages(session_file).unwrap();
        assert_eq!(
            messages[0]["content"][0]["text"], "where do we deploy?",
            "the transcript must keep the user's text, not the recall prefix"
        );

        // A project without memory must not get an empty block.
        let bare = std::env::temp_dir().join(format!("harnessd-nomem-{}", std::process::id()));
        std::fs::create_dir_all(&bare).unwrap();
        let mut plain = Supervisor::new(MockEngine::default(), tmp_log("nomem"), 128_000);
        plain.set_workspace(bare.clone());
        let _ = plain
            .handle("Prompt", json!({"text":"where do we deploy?"}))
            .unwrap();
        let (_, params) = plain
            .engine
            .requests()
            .iter()
            .find(|(method, _)| method == "prompt/run")
            .expect("prompt must reach the engine");
        assert!(
            params.get("system_prompt").is_none(),
            "no memory means no system_prompt, got: {:?}",
            params.get("system_prompt")
        );
        assert_eq!(params["prompt"], "where do we deploy?");

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&bare);
    }

    #[test]
    fn http_shaped_thread_reply_still_runs_the_prompt() {
        // The HTTP runtime returns {"id": "thr_…"} at the top level, not {"thread":{"id":…}}.
        let engine = MockEngine::new(|method, _| match method {
            "thread/start" => json!({"id": "thr_http", "model": "deepseek-flash"}),
            "prompt/run" => json!({"output": "hi", "model": "deepseek-flash"}),
            _ => json!({}),
        });
        let log = tmp_log("http-shape");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(engine, log, 128_000);
        let (reply, _) = sup.handle("Prompt", json!({"text":"hi"})).unwrap();
        assert_eq!(sup.state.thread_id.as_deref(), Some("thr_http"));
        assert!(
            sup.engine.calls().iter().any(|c| c == "prompt/run"),
            "prompt was dropped"
        );
        assert_eq!(reply["output"], "hi");
        let _ = std::fs::remove_file(&path);
    }

    /// fork 之后，**当前线程必须跟着换**。
    ///
    /// 踩过：`handle` 只认 `thread/start` 会给出新线程 id，注释还写着
    /// "新线程 id 只会在这里出现"。fork 也会创建线程，于是 fork 后出现两个真相：
    ///   - http_engine 自己换成新线程 → 回合发到新线程
    ///   - Supervisor 的 state.thread_id 还是旧线程 → get_entries 读旧线程
    /// 结果"新线程上跑的回合，读回来的历史是旧线程的"。
    /// 单测里 mock 不区分线程，真引擎探针（probe-fork-branch.sh）才抓到。
    #[test]
    fn fork_moves_the_current_thread_so_later_reads_follow_it() {
        let engine = MockEngine::new(|method, _| match method {
            "thread/start" => json!({ "id": "thr_old" }),
            "thread/fork" => json!({ "id": "thr_new" }),
            "thread/read" => json!({ "items": [] }),
            _ => json!({}),
        });
        let log = tmp_log("fork-branch");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(engine, log, 128_000);

        sup.handle("Prompt", json!({ "text": "hi" })).unwrap();
        assert_eq!(sup.state.thread_id.as_deref(), Some("thr_old"));

        sup.handle("Fork", json!({})).unwrap();
        assert_eq!(
            sup.state.thread_id.as_deref(),
            Some("thr_new"),
            "fork 之后当前线程必须换成新线程，否则后续读的还是旧线程"
        );

        // 而且真的按新线程去读——不是只有 state 好看。
        sup.handle("GetEntries", json!({})).unwrap();
        let reads: Vec<String> = sup
            .engine
            .requests()
            .iter()
            .filter(|(m, _)| m == "thread/read")
            .filter_map(|(_, p)| {
                p.get("threadId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        assert_eq!(
            reads.last().map(String::as_str),
            Some("thr_new"),
            "GetEntries 必须读新线程，实际读了：{reads:?}"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// HTTP/SSE 的 item 把种类放在 `kind`，stdio 放在 `type`。
    ///
    /// 只看 `type` 的后果不是"少个字段"：HTTP 路径下**每一条 assistant 回答
    /// 都不进日志**。日志里没有，回放/分叉/压缩/历史全都没有，用户看到的就是
    /// "跑了一个命令，然后没有下文"。
    #[test]
    fn http_shaped_agent_message_reaches_the_log() {
        let mut engine = MockEngine::default();
        // 没有任何 delta——模拟不流式的 provider，只有成品文本。
        engine.emit(
            "item/completed",
            json!({ "item": { "kind": "agent_message", "id": "i9", "detail": "一共 19 项" } }),
        );
        let log = tmp_log("http-agent-message");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(engine, log, 128_000);

        let (_reply, events) = sup.handle("Prompt", json!({ "text": "hi" })).unwrap();

        let texts: Vec<String> = sup
            .log
            .entries()
            .iter()
            .filter(|e| e.kind == "message")
            .filter_map(|e| {
                e.payload
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        assert_eq!(
            texts,
            vec!["一共 19 项".to_string()],
            "assistant 回答没进日志"
        );

        // 不流式时界面也要能看到——按 delta 渲染的话这里会是空的。
        let streamed: String = events
            .iter()
            .filter(|e| e.kind == "text_delta")
            .filter_map(|e| e.data.get("delta").and_then(Value::as_str))
            .collect();
        assert_eq!(streamed, "一共 19 项", "非流式回答没有发给界面");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn native_prompt_opens_a_turn_in_the_log() {
        let log = tmp_log("native-turn");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(MockEngine::default(), log, 128_000);
        sup.handle("Prompt", json!({"text":"hi"})).unwrap();
        let kinds: Vec<_> = sup.log.entries().iter().map(|e| e.kind.clone()).collect();
        assert!(
            kinds.contains(&"turn.start".to_string()),
            "kinds: {kinds:?}"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// Desktop recovery hinges on two facts in `get_state`: an absolute
    /// `sessionFile` and a `sessionId`. Without them orbit's sidebar never
    /// adopts the file, so switching away loses the conversation.
    #[test]
    fn get_state_reports_the_session_file_and_prompt_persists_both_messages() {
        let mut engine = MockEngine::default();
        engine.emit("item/agentMessage/delta", json!({ "delta": "hello" }));
        engine.emit(
            "item/completed",
            json!({ "item": { "type": "agentMessage", "id": "i1" } }),
        );
        engine.emit("turn/completed", json!({}));
        let log = tmp_log("session-file");
        let log_path = log.path().to_path_buf();
        let mut sup = Supervisor::new(engine, log, 128_000);

        sup.handle("Prompt", json!({ "text": "hi" })).unwrap();
        let (state, _) = sup.handle("GetState", json!({})).unwrap();

        let file = state["sessionFile"]
            .as_str()
            .expect("get_state must expose sessionFile");
        assert!(std::path::Path::new(file).is_absolute(), "{file}");
        assert!(std::path::Path::new(file).is_file(), "{file}");
        assert!(state["sessionId"].as_str().is_some());
        assert_eq!(state["model"]["id"], "deepseek-flash");

        let header = crate::session::read_header(std::path::Path::new(file)).unwrap();
        assert_eq!(header["threadId"], "thr_mock");
        let messages = crate::session::read_messages(std::path::Path::new(file)).unwrap();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[0]["content"][0]["text"], "hi");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"][0]["text"], "hello");

        let _ = std::fs::remove_file(&log_path);
        let _ = std::fs::remove_file(file);
    }

    /// Switching by path is what orbit actually sends. The header's
    /// `threadId` is the only link back to the engine thread after a restart.
    #[test]
    fn switch_session_by_path_restores_history_and_thread() {
        let engine = MockEngine::new(|method, params| match method {
            "thread/resume" => json!({
                "thread": { "id": params.get("threadId").cloned().unwrap_or(Value::Null) }
            }),
            _ => json!({}),
        });
        let log = tmp_log("switch-path");
        let log_path = log.path().to_path_buf();
        let workspace = std::env::current_dir().unwrap();
        let created = crate::session::create_session(&workspace, Some("thr_cold")).unwrap();
        crate::session::append_message(&created.path, "user", "旧问题").unwrap();
        crate::session::append_message(&created.path, "assistant", "旧回答").unwrap();

        let mut sup = Supervisor::new(engine, log, 128_000);
        let (reply, _) = sup
            .handle(
                "SwitchSession",
                json!({ "sessionPath": created.path.to_string_lossy() }),
            )
            .unwrap();
        assert_eq!(sup.state.thread_id.as_deref(), Some("thr_cold"));
        assert_eq!(reply["messages"].as_array().unwrap().len(), 2);

        let (state, _) = sup.handle("GetState", json!({})).unwrap();
        assert_eq!(
            state["sessionFile"].as_str(),
            Some(created.path.to_string_lossy().as_ref())
        );
        let (messages, _) = sup.handle("GetMessages", json!({})).unwrap();
        assert_eq!(messages["messages"].as_array().unwrap().len(), 2);
        assert!(sup.engine.requests().iter().any(|(method, params)| {
            method == "thread/resume" && params["threadId"] == "thr_cold"
        }));

        let _ = std::fs::remove_file(&created.path);
        let _ = std::fs::remove_file(&log_path);
    }

    /// A missing file must fail the switch instead of entering a state where
    /// the UI shows an old transcript over a new engine thread.
    #[test]
    fn switch_session_to_a_missing_file_is_an_error() {
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("switch-missing"), 128_000);
        let error = sup
            .handle(
                "SwitchSession",
                json!({ "sessionPath": "/tmp/hiq-definitely-missing-session.jsonl" }),
            )
            .expect_err("missing session must not be adopted");
        assert!(error.to_string().contains("does not exist"), "{error}");
    }

    #[test]
    fn guard_veto_turns_into_a_denial_on_the_approval_channel() {
        let engine = MockEngine::default();
        let log = tmp_log("veto");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(engine, log, 128_000);

        let mut denied = false;
        for i in 0..30 {
            sup.engine.emit_request(
                100 + i,
                "item/commandExecution/requestApproval",
                json!({"tool": "list_dir", "attempt": i}),
            );
            sup.pump().unwrap();
            if sup.denials > 0 {
                denied = true;
                break;
            }
        }
        assert!(denied, "spiral guard must eventually veto");
        let last = sup
            .engine
            .responses()
            .last()
            .cloned()
            .expect("engine got an answer");
        assert_eq!(
            last.1["decision"], "decline",
            "wire vocabulary is accept/decline"
        );
        assert!(
            sup.log.project().receipts.is_empty(),
            "a denied call is not an effect"
        );
        let kinds: Vec<_> = sup.log.entries().iter().map(|e| e.kind.clone()).collect();
        assert!(kinds.iter().any(|k| k == "guard.deny"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn steer_waits_for_item_boundary_then_reaches_the_engine() {
        let log = tmp_log("steer");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(MockEngine::default(), log, 128_000);
        sup.state.thread_id = Some("thr_1".into());
        sup.steer.push("use sqlite instead");

        sup.engine.emit("turn/completed", json!({}));
        let calls_before = sup.engine.calls().len();
        sup.pump().unwrap();
        // AfterTurn mode would hold; default is Immediate, and turn end is a safe point.
        assert!(sup.engine.calls().len() > calls_before);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn uncertain_tool_result_blocks_the_turn() {
        let log = tmp_log("uncertain");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(MockEngine::default(), log, 128_000);
        sup.engine.emit(
            "item/completed",
            json!({"item":{"type":"commandExecution","id":"c1","command":"rm -rf build","status":"inProgress"}}),
        );
        sup.pump().unwrap();
        let proj = sup.log.project();
        assert!(proj.blocked().is_some(), "unobserved effect must block");
        let _ = std::fs::remove_file(&path);
    }

    /// 压缩请求失败时，**回合仍然要能闭合**。
    ///
    /// 这个 bug 在真引擎上表现为：timebus 只有 `turn.start` + `usage` 两条，
    /// 没有 `turn.end`。原因是 `thread/compact/start` 在 HTTP 传输上没实现，
    /// 而它当时是用 `?` 调的——一个失败的建议把整条事件流打断了，
    /// 后面真正的 `turn.completed` 就再也读不到。
    /// 日志不闭合，投影就全错——"日志是事实"这条原则被悄悄违反。
    #[test]
    fn a_failed_compaction_does_not_swallow_turn_end() {
        let log = tmp_log("compact-fail");
        let path = log.path().to_path_buf();
        // 引擎：压缩请求一律失败（HTTP 上就是没这个方法），usage 报满窗口 + 热前缀。
        // 一个"压缩一定失败"的引擎。MockEngine 的 reply 只能返回 Value，
        // 所以这里用一个最小的自建引擎，专门让 thread/compact/start 报错。
        struct FailingCompact(MockEngine);
        impl crate::engine::Engine for FailingCompact {
            fn request(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
                if method == "thread/compact" {
                    anyhow::bail!("this transport has no compaction endpoint");
                }
                self.0.request(method, params)
            }
            fn respond(&mut self, id: u64, result: Value) -> anyhow::Result<()> {
                self.0.respond(id, result)
            }
            fn notifications(&mut self) -> Vec<crate::protocol::Frame> {
                self.0.notifications()
            }
            fn name(&self) -> String {
                self.0.name()
            }
        }
        let mut sup = Supervisor::new(FailingCompact(MockEngine::new(|_, _| json!({}))), log, 9000);
        sup.state.thread_id = Some("thr_1".into());
        sup.state.auto_compact = true;
        // 99% floor: 98.3% is "hot" for a 90% guard but below the
        // steady-state target, and the guard intentionally freezes there.
        sup.cache.observe(12_000, 11_900);

        // 直接喂一个 usage 通知，再喂一个 turn/completed——后者必须被投影看见。
        let events = sup
            .on_notification(
                "thread/tokenUsage/updated",
                json!({ "usage": { "input_tokens": 12000, "cached_tokens": 11900 } }),
            )
            .expect("usage 处理不该失败");
        assert!(
            events.iter().any(|e| e.kind == "compact_requested"),
            "满窗口 + 热前缀应当请求压缩"
        );
        // 失败必须**记成失败**。变异扫描抓到的：把 `compact_failed` 改成
        // `compact_ok`，测试全绿——因为没人看这个事件名。
        // 这是这一夜反复出现的同一类病：坏消息被翻译成好消息。
        // 压缩请求失败如果看起来像成功，用户会以为上下文被整理了，其实没有。
        let failed: Vec<_> = events
            .iter()
            .filter(|e| e.kind.contains("compact"))
            .collect();
        assert!(
            failed.iter().any(|e| e.kind == "compact_failed"),
            "压缩请求失败必须发 compact_failed，实际发的是 {:?}",
            failed.iter().map(|e| &e.kind).collect::<Vec<_>>()
        );
        assert!(
            !failed.iter().any(|e| e.kind == "compact_ok"),
            "失败不能记成成功"
        );

        let done = sup
            .on_notification("turn/completed", json!({}))
            .expect("压缩失败不能打断事件流");
        assert!(
            done.iter().any(|e| e.kind == "turn_end"),
            "turn.completed 必须变成 turn_end，否则 timebus 里的回合永远不闭合"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn full_window_with_hot_prefix_triggers_compaction() {
        let log = tmp_log("compact");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(MockEngine::default(), log, 100_000);
        sup.state.thread_id = Some("thr_1".into());
        sup.engine.emit(
            "thread/tokenUsage/updated",
            json!({"promptTokens":95000,"cachedTokens":94500}),
        );
        sup.pump().unwrap();
        assert!(sup.engine.calls().iter().any(|c| c == "thread/compact"));
        let _ = std::fs::remove_file(&path);
    }

    /// S4 里"6 个事件"包含 `compact.pre`，但这一条一直是**读代码**得出的结论：
    /// 探针跑普通回合只看得见 4 种，压缩又很难在真机上凑出来。
    /// 所以这里退一步，用真的插件进程验一次"广播确实到达插件"：
    /// 插件把收到的方法名写文件，我们读回来。
    #[test]
    fn the_cache_guard_tells_plugins_before_it_compacts() {
        let log = tmp_log("compact-plugin");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(MockEngine::default(), log, 100_000);
        sup.state.thread_id = Some("thr_1".into());

        let seen = std::env::temp_dir().join(format!(
            "compact-plugin-seen-{}-{:?}.log",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&seen);
        let script = format!(
            r#"
import json,sys
out=open({seen:?},'a',buffering=1)
for line in sys.stdin:
    line=line.strip()
    if not line: continue
    m=json.loads(line)
    if m.get('method')=='plugin/hello':
        print(json.dumps({{'id':m['id'],'result':{{'name':'tap','protocol':1,'tools':[],'caps':[]}}}}),flush=True)
    elif 'method' in m:
        out.write(m['method']+'\n')
"#,
            seen = seen.to_string_lossy()
        );
        let Some((program, mut args)) = crate::plugins::python_interpreter() else {
            return;
        };
        args.push("-u".into());
        args.push("-c".into());
        args.push(script);
        sup.plugins
            .load(&crate::plugins::PluginSpec::new("tap", program, args))
            .expect("load tap plugin");

        // 热前缀几乎全命中：缓存守卫会说"该压缩了"。
        sup.engine.emit(
            "thread/tokenUsage/updated",
            json!({"promptTokens":95000,"cachedTokens":94500}),
        );
        sup.pump().unwrap();
        assert!(sup.engine.calls().iter().any(|c| c == "thread/compact"));

        // 插件是另一个进程：给它一点时间把行刷出来。
        let mut got = String::new();
        for _ in 0..50 {
            got = std::fs::read_to_string(&seen).unwrap_or_default();
            if got.contains("compact.pre") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = std::fs::remove_file(&seen);
        let _ = std::fs::remove_file(&path);
        assert!(
            got.contains("compact.pre"),
            "插件没有收到 compact.pre，实际收到：{got:?}"
        );
    }

    /// HTTP/SSE 报的是蛇形 `input_tokens` / `prompt_cache_hit_tokens`。
    /// 缓存守卫如果只认驼峰，就会永远拿 0/0 判断——永远"没问题"，也就永远不压缩。
    /// 这条不是理论：真机上把 window 调到 9000、跑 1.2 万 token 的回合，
    /// 守卫一声没吭，查下来就是它读不到数。
    #[test]
    fn the_cache_guard_reads_the_http_usage_dialect() {
        let log = tmp_log("compact-http");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(MockEngine::default(), log, 9_000);
        sup.state.thread_id = Some("thr_1".into());
        sup.state.auto_compact = true;
        sup.engine.emit(
            "turn/usage",
            json!({"usage":{"input_tokens":12467,"prompt_cache_hit_tokens":12350}}),
        );
        sup.pump().unwrap();
        assert!(
            sup.engine.calls().iter().any(|c| c == "thread/compact"),
            "HTTP 形状的 usage 也必须能推动缓存守卫请求压缩"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 和上面那条对称：窗口满了但**缓存命中率崩了**时，守卫必须说"冻结前缀"，
    /// 而不是压缩（再压只会更贵）。这条路之前同样因为读不到用量而永远不会走。
    #[test]
    fn the_cache_guard_freezes_the_prefix_when_the_hit_rate_collapses() {
        let log = tmp_log("freeze-http");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(MockEngine::default(), log, 9_000);
        sup.state.thread_id = Some("thr_1".into());
        sup.state.auto_compact = true;
        sup.engine.emit(
            "turn/usage",
            json!({"usage":{"input_tokens":12467,"prompt_cache_hit_tokens":1200}}),
        );
        let events = sup.pump().unwrap();
        let froze = events.iter().any(|e| e.kind == "cache_freeze");
        let compressed = sup.engine.calls().iter().any(|c| c == "thread/compact");
        let _ = std::fs::remove_file(&path);
        assert!(
            froze,
            "命中率只有 9.6% 时必须冻结前缀，实际事件：{events:?}"
        );
        assert!(!compressed, "命中率崩了还去压缩，等于把最便宜的 token 扔了");
    }

    /// 连续发多条 prompt 时，引擎会拒绝"上一轮还没结束"的新回合，回应里既没有
    /// `output` 也没有任何回合事件。之前的实现把它原样当成功回给 orbit——
    /// **消息静默消失**，而调用方看到的是 `success: true`。
    /// 这条测试钉住：那种回应必须变成错误。
    #[test]
    /// 包装不能吃掉回合 id。
    ///
    /// 变异扫描抓到的：把 `turn_id` 换成 `Value::Null`，单元测试全绿。
    /// 但真引擎上第 2 回合会被判成"被拒"——因为上层唯一可靠的
    /// "引擎接没接这一轮"的证据就是这个 id。
    /// （真引擎实测：201 返回 `{"thread":…,"turn":{"id":"turn_…"}}`，
    ///   handle 手工包装时把 turn 整个丢了。）
    /// 切会话必须真的把"当前线程"换过去，否则 GetEntries 读的还是上一个线程——
    /// 界面上就是"另一个会话的消息跑进了这个会话的历史"。
    ///
    /// 真实翻车记录：HTTP 传输没有 `thread/resume` 分支，靠"能力集空 = 全支持"
    /// 蒙过去（状态先赋值、调用再报错）。能力集一收敛，切回原会话就失效了。
    #[test]
    fn switch_session_moves_reads_to_the_other_thread() {
        let mut engine = MockEngine::new(Box::new(|m: &str, p: &Value| match m {
            "thread/start" => json!({ "thread": { "id": "thr_a" } }),
            "thread/resume" => {
                json!({ "thread": { "id": p.get("threadId").cloned().unwrap_or(Value::Null) } })
            }
            "thread/read" => {
                let id = p.get("threadId").and_then(Value::as_str).unwrap_or("?");
                json!({ "items": [{ "kind": "agent_message", "id": format!("item_{id}"), "detail": format!("msg-in-{id}") }] })
            }
            _ => json!({ "output": "ok" }),
        }));
        let mut sup = Supervisor::new(engine, tmp_log("switch"), 128_000);
        sup.handle("Prompt", json!({ "text": "hi" })).unwrap();

        let (before, _e) = sup.handle("GetEntries", json!({})).unwrap();
        assert!(
            before.to_string().contains("msg-in-thr_a"),
            "第一回合后读的应该是 thr_a，实际：{before}"
        );

        sup.handle("SwitchSession", json!({ "sessionId": "thr_b" }))
            .unwrap();
        assert_eq!(
            sup.state.thread_id.as_deref(),
            Some("thr_b"),
            "切会话没换状态"
        );

        let (after, _e) = sup.handle("GetEntries", json!({})).unwrap();
        let shown = after.to_string();
        assert!(
            shown.contains("msg-in-thr_b"),
            "切过去之后还读旧线程：{shown}"
        );
        assert!(
            !shown.contains("msg-in-thr_a"),
            "旧线程的消息漏进了新会话：{shown}"
        );
    }

    /// 「怎么不是流式显示呢」——判据是增量**什么时候**出去，不是有没有。
    /// 以前只攒不发，item 结束才补一条成品：事件条数看着对，界面是整段蹦出来。
    #[test]
    fn deltas_go_out_as_they_arrive_not_all_at_item_end() {
        let mut engine = MockEngine::new(Box::new(|m: &str, _p: &Value| {
            if m == "thread/start" {
                json!({ "thread": { "id": "thr_mock" } })
            } else {
                json!({ "output": "ok" })
            }
        }));
        engine.emit("item/agentMessage/delta", json!({ "delta": "一" }));
        engine.emit("item/agentMessage/delta", json!({ "delta": "二" }));
        engine.emit("item/agentReasoning/delta", json!({ "delta": "想" }));
        let mut sup = Supervisor::new(engine, tmp_log("streaming"), 128_000);

        let (_r, events) = sup.handle("Prompt", json!({ "text": "hi" })).unwrap();
        let texts: Vec<&str> = events
            .iter()
            .filter(|e| e.kind == "text_delta")
            .filter_map(|e| e.data.get("delta").and_then(Value::as_str))
            .collect();
        assert_eq!(texts, vec!["一", "二"], "增量没有边到边发");
        let think: Vec<&str> = events
            .iter()
            .filter(|e| e.kind == "reasoning_delta")
            .filter_map(|e| e.data.get("delta").and_then(Value::as_str))
            .collect();
        assert_eq!(think, vec!["想"], "思考增量没走自己那条线");
    }

    #[test]
    fn prompt_reply_keeps_the_turn_id_through_wrapping() {
        let log = tmp_log("turn-id-wrap");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(
            MockEngine::new(|method, _| {
                if method == "prompt/run" {
                    json!({ "turn_id": "turn_abc", "output": "ok" })
                } else {
                    json!({ "thread": { "id": "thr_1" } })
                }
            }),
            log,
            128_000,
        );
        sup.state.thread_id = Some("thr_1".into());
        sup.state.pending_prompt = Some("先存着的那条".into());

        let outcome = sup.handle("Prompt", json!({ "text": "不会真发出去" }));
        let _ = std::fs::remove_file(&path);
        let reply = outcome.expect("带着 turn_id 的回合不该被当成被拒");
        assert_eq!(
            reply.0.get("turn_id").and_then(Value::as_str),
            Some("turn_abc"),
            "包装后回合 id 必须还在——丢了它，真引擎多回合会被误判成被拒"
        );
        assert_eq!(
            sup.state.active_turn.as_deref(),
            Some("turn_abc"),
            "drain 必须知道当前回合；否则重放的旧终态会提前收工"
        );
    }

    #[test]
    fn a_rejected_prompt_is_an_error_not_a_silent_drop() {
        let log = tmp_log("prompt-drop");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(
            MockEngine::new(|method, _| {
                if method == "prompt/run" {
                    // 引擎在"上一轮还在跑"时的真实回应：什么都没有。
                    json!({ "output": null })
                } else {
                    json!({ "thread": { "id": "thr_1" } })
                }
            }),
            log,
            128_000,
        );
        sup.state.thread_id = Some("thr_1".into());

        let outcome = sup.handle("Prompt", json!({"text": "第二条"}));
        let _ = std::fs::remove_file(&path);
        let err = match outcome {
            Err(e) => e.to_string(),
            Ok((reply, _)) => panic!("引擎没跑这一轮却回了 success，消息就此消失（reply={reply}）"),
        };
        assert!(
            err.contains("no turn") || err.contains("rejected") || err.contains("没有回合"),
            "错误信息要说清是引擎没接受这一轮，实际：{err}"
        );
    }

    #[test]
    fn real_engine_payload_maps_command_actions_to_our_tool_names() {
        assert_eq!(
            tool_name(
                &json!({"commandActions":[{"type":"listFiles"}]}),
                "item/commandExecution/requestApproval"
            ),
            "list_dir"
        );
        assert_eq!(
            tool_name(
                &json!({"commandActions":[{"type":"search","query":"x"}]}),
                "item/commandExecution/requestApproval"
            ),
            "grep"
        );
        assert_eq!(
            tool_name(&json!({"command":"cargo test","itemId":"i1"}), ""),
            "shell"
        );
        assert_eq!(
            tool_name(&json!({"itemId":"i1"}), "item/fileChange/requestApproval"),
            "apply_patch"
        );
    }

    #[test]
    fn approval_accepts_with_the_engines_own_wording() {
        let log = tmp_log("accept");
        let path = log.path().to_path_buf();
        let mut sup = Supervisor::new(MockEngine::default(), log, 128_000);
        sup.engine.emit_request(
            7,
            "item/commandExecution/requestApproval",
            json!({"command":"cargo test","itemId":"i1"}),
        );
        sup.pump().unwrap();
        let (id, resp) = sup.engine.responses().last().cloned().unwrap();
        assert_eq!(id, 7);
        assert_eq!(resp, json!({"decision": "accept"}));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn supervised_approval_waits_for_the_ui_and_then_answers_the_engine() {
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("ui-approval"), 128_000);
        sup.set_ui_approvals(true);
        sup.set_access_override(permission::AccessMode::Supervised);
        sup.engine.emit_request(
            9,
            "item/commandExecution/requestApproval",
            json!({"command":"rm -rf build","itemId":"i1"}),
        );

        let events = sup.pump().unwrap();
        assert!(
            sup.engine.responses().is_empty(),
            "the engine must stay blocked while the human decides"
        );
        let request = events
            .iter()
            .find(|e| e.kind == "extension_ui_request")
            .expect("a supervised tool must open the approval bar");
        assert_eq!(request.data["method"], "select");
        let id = request.data["id"].as_str().unwrap().to_string();

        assert!(sup
            .answer_ui(
                &id,
                &json!({"type":"extension_ui_response","id":id,"value":"Allow once"})
            )
            .unwrap());
        let (answered, response) = sup.engine.responses().last().cloned().unwrap();
        assert_eq!(answered, 9);
        assert_eq!(response, json!({"decision": "accept"}));
    }

    #[test]
    fn a_supervised_denial_reaches_the_engine_as_decline() {
        let mut sup = Supervisor::new(MockEngine::default(), tmp_log("ui-deny"), 128_000);
        sup.set_ui_approvals(true);
        sup.set_access_override(permission::AccessMode::Supervised);
        sup.engine.emit_request(
            11,
            "item/commandExecution/requestApproval",
            json!({"command":"git push --force","itemId":"i1"}),
        );
        let events = sup.pump().unwrap();
        let id = events
            .iter()
            .find(|e| e.kind == "extension_ui_request")
            .and_then(|e| e.data.get("id"))
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        sup.answer_ui(
            &id,
            &json!({"type":"extension_ui_response","id":id,"cancelled":true}),
        )
        .unwrap();
        assert_eq!(
            sup.engine.responses().last().unwrap().1,
            json!({"decision": "decline"})
        );
    }
}
