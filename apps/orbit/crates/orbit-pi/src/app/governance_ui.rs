//! Settings → Trust Ladder and Routines.
//!
//! The storage formats and the nine-question gate come from
//! `depie99/Agent-Trust-Ladder`; routine scheduling is Dima's existing
//! `schedule.*` document, wrapped so HIQ can enforce a 60-minute floor and
//! require L6 for the task class before a job may be created.

use serde_json::{json, Value};

use super::*;
use crate::theme::tokens::{ButtonSize, DynamicSpacing, TextSize, BORDER_WIDTH};
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::field::{FormRow, TextField};
use crate::ui::style::surface::SurfaceExt;

const TRUST_QUESTIONS: [&str; 9] = [
    "1. 哪个任务类晋升，哪些仍排除？",
    "2. 关键失败模式及检测方式？",
    "3. 自上次评估新增了什么能力/检查？",
    "4. 观察了哪些正例和反例？",
    "5. 有多少代表性成功运行？",
    "6. verifier 是否会静默失败或与实现共享错误假设？",
    "7. 回滚/隔离路径是什么，是否演练？",
    "8. 哪些人工审批仍必须保留？",
    "9. 评估何时过期/需重验？",
];

const TRUST_ANSWER_PLACEHOLDERS: [&str; 9] = [
    "只晋升这个任务类，其他类保持原级",
    "最可能怎么失败，什么检查能发现",
    "这次新增了哪些测试、证据或保护",
    "至少一个正例和一个反例",
    "代表性运行次数与范围",
    "verifier 的盲区和共享假设",
    "回滚步骤与隔离环境",
    "仍需主人点头的动作",
    "何时失效、何时重新评估",
];

#[derive(Debug, Clone, Default)]
pub(super) struct TrustClassView {
    pub id: String,
    pub label: String,
    pub level: u8,
    pub approvals: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct LedgerView {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct SkillTrustView {
    pub path: String,
    pub origin: String,
    pub trusted: bool,
    pub hash_matches: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct TrustView {
    pub initialized: bool,
    pub policy_path: String,
    pub ledger_path: String,
    pub classes: Vec<TrustClassView>,
    pub ledger: Vec<LedgerView>,
    pub skills: Vec<SkillTrustView>,
}

impl TrustView {
    fn parse(value: &Value) -> Self {
        let classes = value
            .pointer("/policy/task_classes")
            .and_then(Value::as_array)
            .map(|classes| {
                classes
                    .iter()
                    .map(|class| TrustClassView {
                        id: text(class, "id"),
                        label: text(class, "label"),
                        level: class.get("ceiling").and_then(Value::as_u64).unwrap_or(0) as u8,
                        approvals: class
                            .get("approvals")
                            .and_then(Value::as_array)
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let ledger = value
            .get("ledger")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| LedgerView {
                        title: text(entry, "title"),
                        body: text(entry, "body"),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let skills = value
            .get("skills")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| SkillTrustView {
                        path: text(entry, "path"),
                        origin: text(entry, "origin"),
                        trusted: entry
                            .get("trusted")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        hash_matches: entry
                            .get("hash_matches")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            initialized: value
                .get("initialized")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            policy_path: text(value, "policy_path"),
            ledger_path: text(value, "ledger_path"),
            classes,
            ledger,
            skills,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoutineScheduleKind {
    Hourly,
    Daily,
    Weekly,
    Custom,
}

impl RoutineScheduleKind {
    const ALL: [Self; 4] = [Self::Hourly, Self::Daily, Self::Weekly, Self::Custom];

    fn label(self) -> &'static str {
        match self {
            Self::Hourly => "每小时",
            Self::Daily => "每天 09:00",
            Self::Weekly => "每周一 09:00",
            Self::Custom => "自定义 cron",
        }
    }

    fn next(self) -> Self {
        let index = Self::ALL.iter().position(|kind| *kind == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    fn value(self, cron: &str) -> Result<Value, String> {
        match self {
            Self::Hourly => Ok(json!({"every_minutes": 60})),
            Self::Daily => Ok(json!({"cron": "0 9 * * *"})),
            Self::Weekly => Ok(json!({"cron": "0 9 * * 1"})),
            Self::Custom => {
                let cron = cron.trim();
                if cron.is_empty() {
                    return Err("自定义 cron 不能为空".into());
                }
                Ok(json!({"cron": cron}))
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct RoutineView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub schedule: String,
    pub prompt: String,
    pub next_window: Option<String>,
    pub last_state: Option<String>,
    pub last_detail: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct RoutineHistoryView {
    pub job_id: String,
    pub runs: Vec<Value>,
}

#[derive(Clone)]
pub(super) enum GovernanceAction {
    RefreshTrust,
    RefreshRoutines,
    SelectTrustClass(String),
    ToggleAutomationAck,
    Promote,
    Demote,
    RecordEvidence,
    VerdictCycle,
    ApproveSkill(String),
    RevokeSkill(String),
    RoutineScheduleCycle,
    RoutineCreate,
    RoutineToggle { id: String, enabled: bool },
    RoutineRun { id: String },
    RoutineDelete { id: String },
    RoutineHistory { id: String },
}

pub(super) struct TrustUi {
    pub snapshot: Option<TrustView>,
    pub loading: bool,
    pub error: Option<String>,
    pub action: Option<String>,
    pub selected_class: Entity<ComposerInput>,
    pub answers: Vec<Entity<ComposerInput>>,
    pub promote_reason: Entity<ComposerInput>,
    pub demote_reason: Entity<ComposerInput>,
    pub automation_ack: bool,
    pub evidence_claim: Entity<ComposerInput>,
    pub evidence_commands: Entity<ComposerInput>,
    pub evidence_environment: Entity<ComposerInput>,
    pub evidence_result: Entity<ComposerInput>,
    pub evidence_skipped: Entity<ComposerInput>,
    pub evidence_revision: Entity<ComposerInput>,
    pub verdict: usize,
    _subs: Vec<Subscription>,
}

pub(super) struct RoutinesUi {
    pub jobs: Vec<RoutineView>,
    pub loading: bool,
    pub error: Option<String>,
    pub action: Option<String>,
    pub name: Entity<ComposerInput>,
    pub prompt: Entity<ComposerInput>,
    pub task_class: Entity<ComposerInput>,
    pub cron: Entity<ComposerInput>,
    pub schedule_kind: RoutineScheduleKind,
    pub history: Option<RoutineHistoryView>,
    _subs: Vec<Subscription>,
}

pub(super) struct GovernanceUi {
    pub trust: TrustUi,
    pub routines: RoutinesUi,
}

impl GovernanceUi {
    pub(super) fn new(cx: &mut Context<OrbitApp>) -> Self {
        let field = |cx: &mut Context<OrbitApp>,
                     id: &'static str,
                     lines: usize,
                     placeholder: &'static str| {
            cx.new(|cx| {
                ComposerInput::new(cx)
                    .with_element_id(id)
                    .with_key_context("Composer Picker")
                    .with_max_lines(lines)
                    .with_wrap(lines > 1)
                    .with_placeholder(placeholder)
            })
        };
        let selected_class = field(cx, "trust-class", 1, "例如：feature_work");
        let mut answers = Vec::new();
        for (index, (question, placeholder)) in TRUST_QUESTIONS
            .iter()
            .zip(TRUST_ANSWER_PLACEHOLDERS.iter())
            .enumerate()
        {
            answers.push(field(
                cx,
                Box::leak(format!("trust-answer-{}", index + 1).into_boxed_str()),
                3,
                Box::leak(format!("{question}：{placeholder}").into_boxed_str()),
            ));
        }
        let promote_reason = field(cx, "trust-promote-reason", 2, "为什么现在晋升（可留空）");
        let demote_reason = field(cx, "trust-demote-reason", 2, "降级原因（必填）");
        let evidence_claim = field(cx, "trust-evidence-claim", 2, "这次要证明什么");
        let evidence_commands = field(cx, "trust-evidence-commands", 4, "每行一条命令");
        let evidence_environment = field(cx, "trust-evidence-environment", 1, "环境 / 机器 / 版本");
        let evidence_result = field(cx, "trust-evidence-result", 3, "实际输出与结论");
        let evidence_skipped = field(cx, "trust-evidence-skipped", 2, "每行一个跳过的检查");
        let evidence_revision = field(cx, "trust-evidence-revision", 1, "git revision");
        let name = field(cx, "routine-name", 1, "例如：每日早报");
        let prompt = field(cx, "routine-prompt", 6, "交给干净会话的任务说明");
        let task_class = field(cx, "routine-task-class", 1, "docs_and_examples");
        task_class.update(cx, |input, cx| {
            input.set_text("docs_and_examples", cx);
        });
        let cron = field(cx, "routine-cron", 1, "例如：0 9 * * *");
        let mut subs = Vec::new();
        for input in [
            &selected_class,
            &promote_reason,
            &demote_reason,
            &evidence_claim,
            &evidence_commands,
            &evidence_environment,
            &evidence_result,
            &evidence_skipped,
            &evidence_revision,
            &name,
            &prompt,
            &task_class,
            &cron,
        ] {
            subs.push(cx.observe(input, |_, _, cx| cx.notify()));
        }
        for input in &answers {
            subs.push(cx.observe(input, |_, _, cx| cx.notify()));
        }
        Self {
            trust: TrustUi {
                snapshot: None,
                loading: false,
                error: None,
                action: None,
                selected_class,
                answers,
                promote_reason,
                demote_reason,
                automation_ack: false,
                evidence_claim,
                evidence_commands,
                evidence_environment,
                evidence_result,
                evidence_skipped,
                evidence_revision,
                verdict: 0,
                _subs: subs,
            },
            routines: RoutinesUi {
                jobs: Vec::new(),
                loading: false,
                error: None,
                action: None,
                name,
                prompt,
                task_class,
                cron,
                schedule_kind: RoutineScheduleKind::Hourly,
                history: None,
                _subs: Vec::new(),
            },
        }
    }
}

const VERDICTS: [&str; 4] = ["verified-local", "review-required", "blocked", "incomplete"];

impl OrbitApp {
    pub(super) fn refresh_trust(&mut self, cx: &mut Context<Self>) {
        if self.governance.trust.loading {
            return;
        }
        self.governance.trust.loading = true;
        self.governance.trust.error = None;
        let cwd = self.workspace_dir();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    capabilities_ui::bridge_call("trust.snapshot", json!({"cwd": cwd}))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.governance.trust.loading = false;
                match result {
                    Ok(value) => app.governance.trust.snapshot = Some(TrustView::parse(&value)),
                    Err(error) => app.governance.trust.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_routines(&mut self, cx: &mut Context<Self>) {
        if self.governance.routines.loading {
            return;
        }
        self.governance.routines.loading = true;
        self.governance.routines.error = None;
        let cwd = self.workspace_dir();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        capabilities_ui::bridge_call("routine.list", json!({"cwd": cwd}))
                    })
                    .await;
            let _ = this.update(cx, |app, cx| {
                app.governance.routines.loading = false;
                match result {
                    Ok(value) => {
                        app.governance.routines.jobs = parse_routines(&value);
                        app.governance.routines.error = None;
                    }
                    Err(error) => app.governance.routines.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn governance_run(
        &mut self,
        label: impl Into<SharedString>,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
    ) {
        let label: SharedString = label.into();
        let label_text = label.to_string();
        self.governance.trust.action = Some(label_text.clone());
        self.governance.routines.action = Some(label_text.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { capabilities_ui::bridge_call(method, params) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.governance.trust.action = None;
                app.governance.routines.action = None;
                match result {
                    Ok(_) => app.toast_success(label.clone()),
                    Err(error) => app.toast_error(error),
                }
                if method.starts_with("trust.") {
                    app.refresh_trust(cx);
                    if method == "trust.promote" || method == "trust.demote" {
                        app.refresh_routines(cx);
                    }
                } else {
                    app.refresh_routines(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_governance_action(
        &mut self,
        action: GovernanceAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            GovernanceAction::RefreshTrust => self.refresh_trust(cx),
            GovernanceAction::RefreshRoutines => self.refresh_routines(cx),
            GovernanceAction::SelectTrustClass(id) => {
                self.governance
                    .trust
                    .selected_class
                    .update(cx, |input, cx| input.set_text(id, cx));
                cx.notify();
            }
            GovernanceAction::ToggleAutomationAck => {
                self.governance.trust.automation_ack = !self.governance.trust.automation_ack;
                cx.notify();
            }
            GovernanceAction::Promote => {
                let task_class = self
                    .governance
                    .trust
                    .selected_class
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                let answers = self
                    .governance
                    .trust
                    .answers
                    .iter()
                    .map(|input| input.read(cx).text().trim().to_string())
                    .collect::<Vec<_>>();
                if task_class.is_empty() || answers.iter().any(String::is_empty) {
                    self.toast_warning("晋升前必须填写任务类和全部九问");
                    cx.notify();
                    return;
                }
                let current = self
                    .governance
                    .trust
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| {
                        snapshot.classes.iter().find(|class| class.id == task_class)
                    })
                    .map(|class| class.level)
                    .unwrap_or(0);
                let next = current.saturating_add(1);
                if next >= 6 && !self.governance.trust.automation_ack {
                    self.toast_warning("L6 及以上必须先确认自动化边界");
                    cx.notify();
                    return;
                }
                let params = json!({
                    "cwd": self.workspace_dir(),
                    "taskClass": task_class,
                    "level": next,
                    "answers": answers,
                    "reason": self.governance.trust.promote_reason.read(cx).text(),
                    "ownerConfirmed": true,
                    "automationAcknowledged": self.governance.trust.automation_ack,
                });
                self.governance_run("信任等级已晋升", "trust.promote", params, cx);
            }
            GovernanceAction::Demote => {
                let task_class = self
                    .governance
                    .trust
                    .selected_class
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                let reason = self
                    .governance
                    .trust
                    .demote_reason
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                let current = self
                    .governance
                    .trust
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| {
                        snapshot.classes.iter().find(|class| class.id == task_class)
                    })
                    .map(|class| class.level)
                    .unwrap_or(0);
                if task_class.is_empty() || reason.is_empty() {
                    self.toast_warning("降级前必须填写任务类和原因");
                    cx.notify();
                    return;
                }
                if current == 0 {
                    self.toast_warning("该任务类已经在 L0，无法继续降级");
                    cx.notify();
                    return;
                }
                let params = json!({
                    "cwd": self.workspace_dir(),
                    "taskClass": task_class,
                    "level": current - 1,
                    "reason": reason,
                    "ownerConfirmed": true,
                });
                self.governance_run("信任等级已降级", "trust.demote", params, cx);
            }
            GovernanceAction::RecordEvidence => {
                let commands = self
                    .governance
                    .trust
                    .evidence_commands
                    .read(cx)
                    .text()
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                let skipped = self
                    .governance
                    .trust
                    .evidence_skipped
                    .read(cx)
                    .text()
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                let params = json!({
                    "cwd": self.workspace_dir(),
                    "taskClass": self.governance.trust.selected_class.read(cx).text(),
                    "claim": self.governance.trust.evidence_claim.read(cx).text(),
                    "commands": commands,
                    "environment": self.governance.trust.evidence_environment.read(cx).text(),
                    "result": self.governance.trust.evidence_result.read(cx).text(),
                    "skipped": skipped,
                    "revision": self.governance.trust.evidence_revision.read(cx).text(),
                    "verdict": VERDICTS[self.governance.trust.verdict % VERDICTS.len()],
                });
                self.governance_run("证据已写入 ledger", "trust.record_evidence", params, cx);
            }
            GovernanceAction::VerdictCycle => {
                self.governance.trust.verdict =
                    (self.governance.trust.verdict + 1) % VERDICTS.len();
                cx.notify();
            }
            GovernanceAction::ApproveSkill(path) => {
                let params = json!({"cwd": self.workspace_dir(), "path": path});
                self.governance_run("技能信任已批准", "trust.approve_skill", params, cx);
            }
            GovernanceAction::RevokeSkill(path) => {
                let params = json!({"cwd": self.workspace_dir(), "path": path});
                self.governance_run("技能信任已撤销", "trust.revoke_skill", params, cx);
            }
            GovernanceAction::RoutineScheduleCycle => {
                self.governance.routines.schedule_kind =
                    self.governance.routines.schedule_kind.next();
                cx.notify();
            }
            GovernanceAction::RoutineCreate => {
                let name = self
                    .governance
                    .routines
                    .name
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                let prompt = self
                    .governance
                    .routines
                    .prompt
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                let task_class = self
                    .governance
                    .routines
                    .task_class
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                if name.is_empty() || prompt.is_empty() || task_class.is_empty() {
                    self.toast_warning("routine 需要名称、任务类和 prompt");
                    cx.notify();
                    return;
                }
                let schedule = match self
                    .governance
                    .routines
                    .schedule_kind
                    .value(&self.governance.routines.cron.read(cx).text())
                {
                    Ok(schedule) => schedule,
                    Err(error) => {
                        self.toast_warning(error);
                        cx.notify();
                        return;
                    }
                };
                let params = json!({
                    "cwd": self.workspace_dir(),
                    "taskClass": task_class,
                    "job": {
                        "name": name,
                        "prompt": prompt,
                        "schedule": schedule,
                        "target": {"kind": "launch", "cwd": self.workspace_dir()},
                        "enabled": true,
                    }
                });
                self.governance_run("routine 已创建", "routine.save", params, cx);
            }
            GovernanceAction::RoutineToggle { id, enabled } => {
                let params = json!({
                    "cwd": self.workspace_dir(),
                    "jobId": id,
                    "enabled": enabled,
                });
                self.governance_run(
                    if enabled {
                        "routine 已启用"
                    } else {
                        "routine 已停用"
                    },
                    "routine.enable",
                    params,
                    cx,
                );
            }
            GovernanceAction::RoutineRun { id } => {
                let params = json!({"cwd": self.workspace_dir(), "jobId": id});
                self.governance_run("routine 已触发", "routine.run_now", params, cx);
            }
            GovernanceAction::RoutineDelete { id } => {
                let params = json!({"cwd": self.workspace_dir(), "jobId": id});
                self.governance_run("routine 已删除", "routine.delete", params, cx);
            }
            GovernanceAction::RoutineHistory { id } => {
                self.governance.routines.history = Some(RoutineHistoryView {
                    job_id: id.clone(),
                    runs: Vec::new(),
                });
                self.governance.routines.action = Some("routine 历史已刷新".into());
                cx.notify();
                self.refresh_routine_history(id, cx);
            }
        }
    }

    fn refresh_routine_history(&mut self, job_id: String, cx: &mut Context<Self>) {
        let cwd = self.workspace_dir();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    capabilities_ui::bridge_call(
                        "routine.history",
                        json!({"cwd": cwd, "jobId": job_id, "limit": 20}),
                    )
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.governance.routines.action = None;
                match result {
                    Ok(value) => {
                        let runs = value
                            .get("runs")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        if let Some(history) = &mut app.governance.routines.history {
                            history.runs = runs;
                        }
                    }
                    Err(error) => app.toast_error(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn trust_ladder_rows(
        &self,
        theme: Theme,
        this: Entity<OrbitApp>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(error) = &self.governance.trust.error {
            rows.push(self.provider_error_card(theme, "信任阶梯读取失败", error));
        }
        let Some(snapshot) = &self.governance.trust.snapshot else {
            if self.governance.trust.error.is_none() {
                rows.push(self.empty_resource_card(
                    theme,
                    "icons/lock.svg",
                    "正在读取信任阶梯",
                    "策略和 ledger 都保存在工作区 .trust/ 下。",
                ));
            }
            return rows;
        };
        let mut policy_rows = Vec::new();
        policy_rows.push(self.setting_row(
            theme,
            "策略状态",
            Some("读取 .trust/trust-policy.md 与 .trust/ledger.md"),
            Some(if snapshot.initialized {
                "已初始化"
            } else {
                "尚未初始化"
            }),
            Some(self.governance_button(
                "trust-refresh",
                "刷新",
                false,
                theme,
                this.clone(),
                GovernanceAction::RefreshTrust,
            )),
        ));
        for class in &snapshot.classes {
            let approvals = if class.approvals.is_empty() {
                "无额外审批".to_string()
            } else {
                class.approvals.join(" · ")
            };
            let control = self.governance_button(
                format!("trust-select-{}", class.id),
                "设为当前",
                false,
                theme,
                this.clone(),
                GovernanceAction::SelectTrustClass(class.id.clone()),
            );
            policy_rows.push(self.setting_row(
                theme,
                &class.label,
                Some(&format!("{approvals}；id={}", class.id)),
                Some(&format!("L{} · {}", class.level, trust_title(class.level))),
                Some(control),
            ));
        }
        rows.push(self.settings_section_desc(
            theme,
            "任务类信任",
            Some("等级按任务类独立计算，不能跨项目继承。默认策略只读；所有变更都写入 .trust/ledger.md。"),
            policy_rows,
        ));

        let mut promote_rows = Vec::new();
        promote_rows.push(
            self.setting_row(
                theme,
                "任务类",
                Some("填写要晋升或降级的任务类 id"),
                None,
                Some(
                    TextField::new(
                        self.governance.trust.selected_class.clone(),
                        theme.background,
                    )
                    .render(&theme)
                    .into_any_element(),
                ),
            ),
        );
        for (index, input) in self.governance.trust.answers.iter().enumerate() {
            promote_rows.push(
                FormRow::new(
                    TRUST_QUESTIONS[index],
                    TextField::new(input.clone(), theme.background)
                        .multiline(gpui::px(54.))
                        .render(&theme),
                )
                .render(&theme)
                .into_any_element(),
            );
        }
        promote_rows.push(
            FormRow::new(
                "晋升理由（可留空）",
                TextField::new(
                    self.governance.trust.promote_reason.clone(),
                    theme.background,
                )
                .multiline(gpui::px(44.))
                .render(&theme),
            )
            .render(&theme)
            .into_any_element(),
        );
        promote_rows.push(
            div()
                .px(DynamicSpacing::Base16.px(&theme))
                .py(DynamicSpacing::Base12.px(&theme))
                .flex()
                .items_center()
                .justify_between()
                .gap(DynamicSpacing::Base12.px(&theme))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(DynamicSpacing::Base02.px(&theme))
                        .child(
                            div()
                                .text_size(TextSize::Default.px(&theme))
                                .text_color(theme.text_primary)
                                .child("L6 自动化边界"),
                        )
                        .child(
                            div()
                                .text_size(TextSize::Small.px(&theme))
                                .text_color(theme.text_secondary)
                                .child(
                                    "允许 routine / 自动执行前必须明确确认；确认只对本次晋升有效。",
                                ),
                        ),
                )
                .child(self.governance_button(
                    "trust-auto-ack",
                    if self.governance.trust.automation_ack {
                        "已确认"
                    } else {
                        "确认自动化边界"
                    },
                    self.governance.trust.automation_ack,
                    theme,
                    this.clone(),
                    GovernanceAction::ToggleAutomationAck,
                ))
                .into_any_element(),
        );
        promote_rows.push(
            div()
                .px(DynamicSpacing::Base16.px(&theme))
                .py(DynamicSpacing::Base12.px(&theme))
                .flex()
                .justify_end()
                .gap(DynamicSpacing::Base08.px(&theme))
                .child(self.governance_button(
                    "trust-promote",
                    "晋升一级",
                    true,
                    theme,
                    this.clone(),
                    GovernanceAction::Promote,
                ))
                .child(self.governance_button(
                    "trust-demote",
                    "降一级",
                    false,
                    theme,
                    this.clone(),
                    GovernanceAction::Demote,
                ))
                .into_any_element(),
        );
        promote_rows.push(
            FormRow::new(
                "降级原因（降级时必填）",
                TextField::new(
                    self.governance.trust.demote_reason.clone(),
                    theme.background,
                )
                .multiline(gpui::px(44.))
                .render(&theme),
            )
            .render(&theme)
            .into_any_element(),
        );
        rows.push(self.settings_section_desc(
            theme,
            "晋升 / 降级",
            Some("九问必须全部回答；只能逐级晋升；弱、过期、矛盾或不具代表性的证据不晋升。"),
            promote_rows,
        ));

        let mut evidence_rows: Vec<AnyElement> = Vec::new();
        for (label, input, lines) in [
            ("Claim", &self.governance.trust.evidence_claim, 2),
            (
                "命令（每行一条）",
                &self.governance.trust.evidence_commands,
                4,
            ),
            ("环境", &self.governance.trust.evidence_environment, 1),
            ("结果", &self.governance.trust.evidence_result, 3),
            (
                "跳过的检查（每行一条）",
                &self.governance.trust.evidence_skipped,
                2,
            ),
            ("Revision", &self.governance.trust.evidence_revision, 1),
        ] {
            evidence_rows.push(
                FormRow::new(
                    label,
                    TextField::new(input.clone(), theme.background)
                        .multiline(gpui::px(lines as f32 * 22.))
                        .render(&theme),
                )
                .render(&theme)
                .into_any_element(),
            );
        }
        evidence_rows.push(
            div()
                .px(DynamicSpacing::Base16.px(&theme))
                .py(DynamicSpacing::Base12.px(&theme))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(TextSize::Small.px(&theme))
                        .text_color(theme.text_secondary)
                        .child(format!(
                            "结论：{}（点按钮切换）",
                            VERDICTS[self.governance.trust.verdict % VERDICTS.len()]
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap(DynamicSpacing::Base08.px(&theme))
                        .child(self.governance_button(
                            "trust-verdict",
                            "切换结论",
                            false,
                            theme,
                            this.clone(),
                            GovernanceAction::VerdictCycle,
                        ))
                        .child(self.governance_button(
                            "trust-evidence",
                            "写入 ledger",
                            true,
                            theme,
                            this.clone(),
                            GovernanceAction::RecordEvidence,
                        )),
                )
                .into_any_element(),
        );
        rows.push(self.settings_section_desc(
            theme,
            "证据包",
            Some("完成声明必须绑定当前 revision；skipped 单列；verified-local 只代表本机验证。"),
            evidence_rows,
        ));

        let workspace = self.workspace_dir();
        let trusted_paths = snapshot
            .skills
            .iter()
            .map(|skill| (skill.path.as_str(), skill))
            .collect::<std::collections::HashMap<_, _>>();
        let mut skill_rows = Vec::new();
        for skill in self
            .skills
            .iter()
            .filter(|skill| skill.file.starts_with(&workspace))
        {
            let relative = skill
                .file
                .strip_prefix(&workspace)
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| skill.file.display().to_string());
            let trust = trusted_paths.get(relative.as_str()).copied();
            let status = match trust {
                Some(record) if record.trusted => format!("已批准 · 哈希匹配 · {}", record.origin),
                Some(record) if !record.hash_matches => {
                    format!("信任已失效 · 正文已改 · {}", record.origin)
                }
                Some(record) => format!("已记录 · 未批准 · {}", record.origin),
                None => "未记录".to_string(),
            };
            let action = if trust.is_some_and(|record| record.trusted) {
                GovernanceAction::RevokeSkill(relative.clone())
            } else {
                GovernanceAction::ApproveSkill(relative.clone())
            };
            skill_rows.push(self.setting_row(
                theme,
                &skill.name,
                Some(&relative),
                Some(&status),
                Some(self.governance_button(
                    format!("trust-skill-{}", skill.name),
                    if trust.is_some_and(|record| record.trusted) {
                        "撤销信任"
                    } else {
                        "批准"
                    },
                    false,
                    theme,
                    this.clone(),
                    action,
                )),
            ));
        }
        if skill_rows.is_empty() {
            skill_rows.push(self.setting_row(
                theme,
                "工作区内没有可批准的技能",
                Some("技能位于 .agents/skills 或 .pi/skills 时才会出现在这里。"),
                None,
                None,
            ));
        }
        rows.push(self.settings_section_desc(
            theme,
            "技能信任",
            Some("只有主人明确批准才可信；正文改动会让内容哈希失配并自动失效。"),
            skill_rows,
        ));

        rows.push(self.trust_ledger_section(snapshot, theme));
        rows
    }

    fn trust_ledger_section(&self, snapshot: &TrustView, theme: Theme) -> AnyElement {
        let mut entries = snapshot
            .ledger
            .iter()
            .rev()
            .take(20)
            .cloned()
            .collect::<Vec<_>>();
        if entries.is_empty() {
            entries.push(LedgerView {
                title: "还没有记录".into(),
                body: "晋升、降级、证据和技能批准都会追加到这里。".into(),
            });
        }
        let mut board = div()
            .id("trust-ledger-scroll")
            .w_full()
            .max_h(gpui::px(360.))
            .overflow_y_scroll()
            .board_surface(&theme, theme.surface_secondary)
            .flex()
            .flex_col();
        for (index, entry) in entries.into_iter().enumerate() {
            if index > 0 {
                board = board.child(
                    div()
                        .h(BORDER_WIDTH)
                        .mx(DynamicSpacing::Base16.px(&theme))
                        .bg(theme.hairline()),
                );
            }
            board = board.child(
                div()
                    .px(DynamicSpacing::Base16.px(&theme))
                    .py(DynamicSpacing::Base12.px(&theme))
                    .flex()
                    .flex_col()
                    .gap(DynamicSpacing::Base04.px(&theme))
                    .child(
                        div()
                            .text_size(TextSize::Small.px(&theme))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(entry.title),
                    )
                    .child(
                        div()
                            .text_size(TextSize::Small.px(&theme))
                            .text_color(theme.text_secondary)
                            .whitespace_normal()
                            .child(entry.body),
                    ),
            );
        }
        self.settings_section_desc(
            theme,
            "Ledger（最近 20 条）",
            Some(&format!(
                "policy: {} · ledger: {}",
                snapshot.policy_path, snapshot.ledger_path
            )),
            vec![board.into_any_element()],
        )
    }

    pub(super) fn routines_rows(&self, theme: Theme, this: Entity<OrbitApp>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(error) = &self.governance.routines.error {
            rows.push(self.provider_error_card(theme, "Routine 读取失败", error));
        }
        let mut form_rows: Vec<AnyElement> = Vec::new();
        form_rows.push(
            FormRow::new(
                "名称",
                TextField::new(self.governance.routines.name.clone(), theme.background)
                    .render(&theme),
            )
            .render(&theme)
            .into_any_element(),
        );
        form_rows.push(
            FormRow::new(
                "任务类（必须已到 L6）",
                TextField::new(
                    self.governance.routines.task_class.clone(),
                    theme.background,
                )
                .render(&theme),
            )
            .render(&theme)
            .into_any_element(),
        );
        form_rows.push(
            FormRow::new(
                "Prompt（最多 32 KiB）",
                TextField::new(self.governance.routines.prompt.clone(), theme.background)
                    .multiline(gpui::px(132.))
                    .render(&theme),
            )
            .render(&theme)
            .into_any_element(),
        );
        form_rows.push(
            div()
                .px(DynamicSpacing::Base16.px(&theme))
                .py(DynamicSpacing::Base12.px(&theme))
                .flex()
                .items_center()
                .gap(DynamicSpacing::Base08.px(&theme))
                .child(
                    div()
                        .text_size(TextSize::Small.px(&theme))
                        .text_color(theme.text_muted)
                        .child("频率"),
                )
                .child(self.governance_button(
                    "routine-schedule-kind",
                    self.governance.routines.schedule_kind.label(),
                    false,
                    theme,
                    this.clone(),
                    GovernanceAction::RoutineScheduleCycle,
                ))
                .child(
                    div()
                        .text_size(TextSize::Small.px(&theme))
                        .text_color(theme.text_muted)
                        .child("最小间隔 60 分钟"),
                )
                .into_any_element(),
        );
        if self.governance.routines.schedule_kind == RoutineScheduleKind::Custom {
            form_rows.push(
                FormRow::new(
                    "cron",
                    TextField::new(self.governance.routines.cron.clone(), theme.background)
                        .render(&theme),
                )
                .render(&theme)
                .into_any_element(),
            );
        }
        form_rows.push(
            div()
                .px(DynamicSpacing::Base16.px(&theme))
                .py(DynamicSpacing::Base12.px(&theme))
                .flex()
                .justify_end()
                .child(self.governance_button(
                    "routine-create",
                    "创建 routine",
                    true,
                    theme,
                    this.clone(),
                    GovernanceAction::RoutineCreate,
                ))
                .into_any_element(),
        );
        rows.push(self.settings_section_desc(
            theme,
            "新建 routine",
            Some("使用干净会话；同一任务不并发；默认 launch target 指向当前工作区。未达 L6 会被后端拒绝。"),
            form_rows,
        ));

        let mut job_rows = Vec::new();
        job_rows.push(self.setting_row(
            theme,
            "调度状态",
            Some("任务定义与运行记录都由 Dima 的 scheduler 持有"),
            None,
            Some(self.governance_button(
                "routine-refresh",
                "刷新",
                false,
                theme,
                this.clone(),
                GovernanceAction::RefreshRoutines,
            )),
        ));
        if self.governance.routines.jobs.is_empty() {
            job_rows.push(self.setting_row(
                theme,
                "还没有 routine",
                Some("先建一个只读、低风险的例行任务。"),
                None,
                None,
            ));
        }
        for job in &self.governance.routines.jobs {
            let detail = job
                .last_detail
                .clone()
                .or_else(|| {
                    job.last_state
                        .as_deref()
                        .map(|state| format!("last: {state}"))
                })
                .or_else(|| job.next_window.clone());
            let actions = div()
                .flex()
                .items_center()
                .gap(DynamicSpacing::Base06.px(&theme))
                .child(self.governance_button(
                    format!("routine-toggle-{}", job.id),
                    if job.enabled { "停用" } else { "启用" },
                    false,
                    theme,
                    this.clone(),
                    GovernanceAction::RoutineToggle {
                        id: job.id.clone(),
                        enabled: !job.enabled,
                    },
                ))
                .child(self.governance_button(
                    format!("routine-run-{}", job.id),
                    "立即运行",
                    false,
                    theme,
                    this.clone(),
                    GovernanceAction::RoutineRun { id: job.id.clone() },
                ))
                .child(self.governance_button(
                    format!("routine-history-{}", job.id),
                    "历史",
                    false,
                    theme,
                    this.clone(),
                    GovernanceAction::RoutineHistory { id: job.id.clone() },
                ))
                .child(self.governance_button(
                    format!("routine-delete-{}", job.id),
                    "删除",
                    false,
                    theme,
                    this.clone(),
                    GovernanceAction::RoutineDelete { id: job.id.clone() },
                ))
                .into_any_element();
            job_rows.push(self.setting_row(
                theme,
                &job.name,
                Some(&format!("{} · {}", job.schedule, job.prompt)),
                detail.as_deref(),
                Some(actions),
            ));
        }
        rows.push(self.settings_section_desc(
            theme,
            "已安装 routine",
            Some("运行记录由 Dima 的 scheduler/runs.json 持有；HIQ 只读历史，不伪造执行。"),
            job_rows,
        ));

        if let Some(history) = &self.governance.routines.history {
            let mut history_rows = Vec::new();
            if history.runs.is_empty() {
                history_rows.push(self.setting_row(
                    theme,
                    "还没有运行记录",
                    Some(&history.job_id),
                    None,
                    None,
                ));
            }
            for run in history.runs.iter().take(20) {
                let state = run
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let window = run
                    .get("window")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let detail = run
                    .get("detail")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                history_rows.push(self.setting_row(
                    theme,
                    state,
                    Some(&format!("window {window}")),
                    Some(detail),
                    None,
                ));
            }
            rows.push(self.settings_section_desc(
                theme,
                &format!("运行历史 · {}", history.job_id),
                Some("最近 20 条；missed 表示窗口已过但没有投递。"),
                history_rows,
            ));
        }
        rows
    }

    fn governance_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        primary: bool,
        theme: Theme,
        this: Entity<OrbitApp>,
        action: GovernanceAction,
    ) -> AnyElement {
        let variant = if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        Button::new(id, variant)
            .size(ButtonSize::Medium)
            .label(label)
            .on_mouse_up(&theme, move |_, _, cx| {
                this.update(cx, |app, cx| {
                    app.apply_governance_action(action.clone(), cx)
                });
            })
            .into_any_element()
    }
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn trust_title(level: u8) -> &'static str {
    match level {
        0 => "Assist",
        1 => "Safe implementer",
        2 => "Feedback-loop implementer",
        3 => "Behavior verifier",
        4 => "Bounded investigator",
        5 => "Coordinated delivery",
        6 => "Bounded automation",
        _ => "Selective autonomy",
    }
}

fn parse_routines(value: &Value) -> Vec<RoutineView> {
    value
        .get("jobs")
        .and_then(Value::as_array)
        .map(|jobs| {
            jobs.iter()
                .map(|job| {
                    let last = job.get("last_run");
                    RoutineView {
                        id: text(job, "id"),
                        name: text(job, "name"),
                        enabled: job.get("enabled").and_then(Value::as_bool).unwrap_or(false),
                        schedule: schedule_label(job.get("schedule")),
                        prompt: text(job, "prompt"),
                        next_window: job
                            .get("next_window")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        last_state: last
                            .and_then(|last| last.get("state"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        last_detail: last
                            .and_then(|last| last.get("detail"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn schedule_label(schedule: Option<&Value>) -> String {
    let Some(schedule) = schedule else {
        return "未设置".into();
    };
    if let Some(every) = schedule.get("every_minutes").and_then(Value::as_u64) {
        return format!("每 {every} 分钟");
    }
    if let Some(cron) = schedule.get("cron").and_then(Value::as_str) {
        return format!("cron {cron}");
    }
    if let Some(at) = schedule.get("at").and_then(Value::as_str) {
        return format!("一次 · {at}");
    }
    "未设置".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_presets_never_go_below_the_hourly_floor() {
        for kind in [
            RoutineScheduleKind::Hourly,
            RoutineScheduleKind::Daily,
            RoutineScheduleKind::Weekly,
        ] {
            let value = kind.value("").unwrap();
            assert!(
                value.get("every_minutes").is_some() || value.get("cron").is_some(),
                "{kind:?}"
            );
        }
        assert!(RoutineScheduleKind::Custom.value("").is_err());
        assert!(RoutineScheduleKind::Custom.value("*/15 * * * *").is_ok());
    }

    #[test]
    fn trust_snapshot_parses_policy_ledger_and_skills() {
        let view = TrustView::parse(&json!({
            "initialized": true,
            "policy_path": "/repo/.trust/trust-policy.md",
            "ledger_path": "/repo/.trust/ledger.md",
            "policy": {
                "task_classes": [{
                    "id": "feature_work",
                    "label": "功能开发",
                    "ceiling": 3,
                    "approvals": ["approved-spec"]
                }]
            },
            "ledger": [{"title": "promote", "body": "gate"}],
            "skills": [{
                "path": ".agents/skills/review/SKILL.md",
                "origin": "owner",
                "trusted": true,
                "hash_matches": true
            }]
        }));
        assert!(view.initialized);
        assert_eq!(view.classes[0].level, 3);
        assert_eq!(view.ledger[0].title, "promote");
        assert!(view.skills[0].trusted);
    }

    #[test]
    fn routine_list_parses_last_run_and_schedule() {
        let jobs = parse_routines(&json!({
            "jobs": [{
                "id": "job-1",
                "name": "daily",
                "enabled": true,
                "schedule": {"cron": "0 9 * * *"},
                "prompt": "report",
                "next_window": "2030-01-01T01:00:00.000Z",
                "last_run": {"state": "completed", "detail": "ok"}
            }]
        }));
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].schedule, "cron 0 9 * * *");
        assert_eq!(jobs[0].last_state.as_deref(), Some("completed"));
        assert_eq!(jobs[0].last_detail.as_deref(), Some("ok"));
    }
}
