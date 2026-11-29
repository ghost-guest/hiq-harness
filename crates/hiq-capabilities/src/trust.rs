//! Project-local trust policy and append-only evidence ledger.
//!
//! The ladder, the nine-question advancement gate, and the storage layout are
//! copied from `depie99/Agent-Trust-Ladder`:
//! - `skills/atl-trust/references/ladder.md` (L0-L7, gate, downgrade triggers)
//! - `skills/atl-trust/SKILL.md` (policy template and explicit-only updates)
//! - `skills/atl-verify/SKILL.md` (evidence packet and skipped checks)
//!
//! Skill approval follows `liza-studio/skillmem`:
//! - `docs/TZ-provenance-trust.md` (origin, trusted_at, owner-only approval)
//! - `skillmem/storage.py:791-799` (content hash covers title + body)
//! - `skillmem/storage.py:1308-1355` (approval is pinned to the read hash)

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub const TRUST_DIR: &str = ".trust";
pub const POLICY_FILE: &str = "trust-policy.md";
pub const LEDGER_FILE: &str = "ledger.md";
pub const SKILLS_FILE: &str = "skills.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TrustLevel(u8);

impl TrustLevel {
    pub const MIN: Self = Self(0);
    pub const MAX: Self = Self(7);
    pub const L6: Self = Self(6);

    pub fn new(level: u8) -> Result<Self, TrustError> {
        if level <= Self::MAX.0 {
            Ok(Self(level))
        } else {
            Err(TrustError::InvalidLevel(level))
        }
    }

    pub fn as_u8(self) -> u8 {
        self.0
    }

    pub fn label(self) -> String {
        format!("L{}", self.0)
    }

    pub fn title(self) -> &'static str {
        match self.0 {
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

    pub fn parse(value: &str) -> Result<Self, TrustError> {
        let digits = value
            .trim()
            .strip_prefix('L')
            .or_else(|| value.trim().strip_prefix('l'))
            .unwrap_or(value.trim());
        let level = digits
            .parse::<u8>()
            .map_err(|_| TrustError::InvalidLevelText(value.to_string()))?;
        Self::new(level)
    }
}

impl Default for TrustLevel {
    fn default() -> Self {
        Self::MIN
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyEntry {
    pub id: String,
    pub label: String,
    pub ceiling: TrustLevel,
    pub approvals: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustPolicy {
    pub task_classes: Vec<PolicyEntry>,
}

impl TrustPolicy {
    pub fn conservative() -> Self {
        Self {
            task_classes: DEFAULT_CLASSES
                .iter()
                .map(|class| PolicyEntry {
                    id: class.id.to_string(),
                    label: class.label.to_string(),
                    ceiling: TrustLevel::new(class.ceiling).expect("default trust level"),
                    approvals: class
                        .approvals
                        .iter()
                        .map(|approval| (*approval).to_string())
                        .collect(),
                })
                .collect(),
        }
    }

    pub fn get(&self, id: &str) -> Option<&PolicyEntry> {
        self.task_classes.iter().find(|entry| entry.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut PolicyEntry> {
        self.task_classes.iter_mut().find(|entry| entry.id == id)
    }
}

#[derive(Debug, Clone)]
struct DefaultClass {
    id: &'static str,
    label: &'static str,
    ceiling: u8,
    approvals: &'static [&'static str],
}

const DEFAULT_CLASSES: &[DefaultClass] = &[
    DefaultClass {
        id: "docs_and_examples",
        label: "文档与示例",
        ceiling: 5,
        approvals: &["review-before-merge"],
    },
    DefaultClass {
        id: "isolated_refactors",
        label: "隔离重构",
        ceiling: 4,
        approvals: &["review-before-merge"],
    },
    DefaultClass {
        id: "feature_work",
        label: "功能开发",
        ceiling: 3,
        approvals: &["approved-spec"],
    },
    DefaultClass {
        id: "migrations",
        label: "迁移",
        ceiling: 2,
        approvals: &["owner", "rollback-review"],
    },
    DefaultClass {
        id: "auth_payments_privacy",
        label: "鉴权 / 支付 / 隐私",
        ceiling: 2,
        approvals: &["security-review"],
    },
    DefaultClass {
        id: "production_ops",
        label: "生产运维",
        ceiling: 1,
        approvals: &["explicit-human-authorization"],
    },
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LedgerEntry {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillTrust {
    pub path: String,
    pub origin: String,
    pub trusted_at: Option<String>,
    pub trusted_by: Option<String>,
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillStatus {
    pub path: String,
    pub origin: String,
    pub trusted: bool,
    pub trusted_at: Option<String>,
    pub trusted_by: Option<String>,
    pub current_hash: String,
    pub recorded_hash: Option<String>,
    pub hash_matches: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustSnapshot {
    pub initialized: bool,
    pub workspace: String,
    pub policy_path: String,
    pub ledger_path: String,
    pub policy: TrustPolicy,
    pub ledger: Vec<LedgerEntry>,
    pub skills: Vec<SkillStatus>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InitResult {
    pub policy_created: bool,
    pub ledger_created: bool,
}

#[derive(Debug, Clone)]
pub struct AdvancementRequest {
    pub task_class: String,
    pub level: TrustLevel,
    pub answers: Vec<String>,
    pub reason: String,
    pub owner_confirmed: bool,
    pub automation_acknowledged: bool,
}

#[derive(Debug, Clone)]
pub struct DemotionRequest {
    pub task_class: String,
    pub level: TrustLevel,
    pub reason: String,
    pub owner_confirmed: bool,
}

#[derive(Debug, Clone)]
pub struct EvidenceRequest {
    pub task_class: String,
    pub claim: String,
    pub commands: Vec<String>,
    pub environment: String,
    pub result: String,
    pub skipped: Vec<String>,
    pub revision: String,
    pub verdict: String,
}

#[derive(Debug, Error)]
pub enum TrustError {
    #[error("信任等级无效：L{0}")]
    InvalidLevel(u8),
    #[error("信任等级格式无效：{0}")]
    InvalidLevelText(String),
    #[error("任务类不存在：{0}")]
    UnknownTaskClass(String),
    #[error("晋升只能逐级进行：当前 L{current}，请求 L{requested}")]
    LevelSkip { current: u8, requested: u8 },
    #[error("晋升必须由主人明确确认")]
    OwnerRequired,
    #[error("晋升必须回答全部九问")]
    NineAnswersRequired,
    #[error("L6 及以上晋升必须确认自动化边界")]
    AutomationNotAcknowledged,
    #[error("降级必须说明原因")]
    DemotionReasonRequired,
    #[error("证据缺少 {0}")]
    EvidenceIncomplete(&'static str),
    #[error("证据结论无效：{0}")]
    InvalidVerdict(String),
    #[error("策略格式无效：{0}")]
    InvalidPolicy(String),
    #[error("技能路径必须位于当前工作区内：{0}")]
    SkillOutsideWorkspace(String),
    #[error("读取或写入 .trust 失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("序列化信任数据失败：{0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct TrustStore {
    workspace: PathBuf,
}

impl TrustStore {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
        }
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub fn trust_dir(&self) -> PathBuf {
        self.workspace.join(TRUST_DIR)
    }

    pub fn policy_path(&self) -> PathBuf {
        self.trust_dir().join(POLICY_FILE)
    }

    pub fn ledger_path(&self) -> PathBuf {
        self.trust_dir().join(LEDGER_FILE)
    }

    fn skills_path(&self) -> PathBuf {
        self.trust_dir().join(SKILLS_FILE)
    }

    pub fn ensure_initialized(&self) -> Result<InitResult, TrustError> {
        fs::create_dir_all(self.trust_dir())?;
        let policy_created = !self.policy_path().exists();
        if policy_created {
            write_atomic(
                &self.policy_path(),
                &render_policy(&TrustPolicy::conservative()),
            )?;
        }
        let ledger_created = !self.ledger_path().exists();
        if ledger_created {
            write_atomic(
                &self.ledger_path(),
                "# Trust Ledger\n\nAppend-only. Every advancement, downgrade, regression and evidence packet is recorded here.\n",
            )?;
        }
        Ok(InitResult {
            policy_created,
            ledger_created,
        })
    }

    pub fn load_policy(&self) -> Result<(TrustPolicy, bool), TrustError> {
        match fs::read_to_string(self.policy_path()) {
            Ok(text) => Ok((parse_policy(&text)?, true)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok((TrustPolicy::conservative(), false))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn ledger(&self) -> Result<Vec<LedgerEntry>, TrustError> {
        let text = match fs::read_to_string(self.ledger_path()) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        Ok(parse_ledger(&text))
    }

    pub fn snapshot(&self) -> Result<TrustSnapshot, TrustError> {
        let (policy, initialized) = self.load_policy()?;
        Ok(TrustSnapshot {
            initialized,
            workspace: self.workspace.display().to_string(),
            policy_path: self.policy_path().display().to_string(),
            ledger_path: self.ledger_path().display().to_string(),
            policy,
            ledger: self.ledger()?,
            skills: self.skill_statuses()?,
        })
    }

    pub fn promote(&self, request: AdvancementRequest) -> Result<TrustSnapshot, TrustError> {
        if !request.owner_confirmed {
            return Err(TrustError::OwnerRequired);
        }
        if request.answers.len() != 9
            || request
                .answers
                .iter()
                .any(|answer| answer.trim().is_empty())
        {
            return Err(TrustError::NineAnswersRequired);
        }
        if request.level >= TrustLevel::L6 && !request.automation_acknowledged {
            return Err(TrustError::AutomationNotAcknowledged);
        }
        let (mut policy, _) = self.load_policy()?;
        let entry = policy
            .get_mut(&request.task_class)
            .ok_or_else(|| TrustError::UnknownTaskClass(request.task_class.clone()))?;
        let current = entry.ceiling;
        if request.level.as_u8() != current.as_u8().saturating_add(1) {
            return Err(TrustError::LevelSkip {
                current: current.as_u8(),
                requested: request.level.as_u8(),
            });
        }
        let reason = request.reason.trim();
        let title = format!(
            "{} — promote {} {} → {}",
            now_rfc3339(),
            request.task_class,
            current.label(),
            request.level.label()
        );
        let mut body = String::new();
        body.push_str("- actor: owner-ui\n");
        body.push_str(&format!("- task_class: {}\n", request.task_class));
        body.push_str(&format!("- from: {}\n", current.label()));
        body.push_str(&format!("- to: {}\n", request.level.label()));
        if !reason.is_empty() {
            body.push_str(&format!("- reason: {reason}\n"));
        }
        body.push_str("- gate:\n");
        for (index, answer) in request.answers.iter().enumerate() {
            body.push_str(&format!("  {}. {}\n", index + 1, answer.trim()));
        }
        entry.ceiling = request.level;
        self.save_policy(&policy)?;
        self.append_ledger(&title, &body)?;
        self.snapshot()
    }

    pub fn demote(&self, request: DemotionRequest) -> Result<TrustSnapshot, TrustError> {
        if !request.owner_confirmed {
            return Err(TrustError::OwnerRequired);
        }
        let reason = request.reason.trim();
        if reason.is_empty() {
            return Err(TrustError::DemotionReasonRequired);
        }
        let (mut policy, _) = self.load_policy()?;
        let entry = policy
            .get_mut(&request.task_class)
            .ok_or_else(|| TrustError::UnknownTaskClass(request.task_class.clone()))?;
        let current = entry.ceiling;
        if request.level >= current {
            return Err(TrustError::LevelSkip {
                current: current.as_u8(),
                requested: request.level.as_u8(),
            });
        }
        entry.ceiling = request.level;
        let title = format!(
            "{} — demote {} {} → {}",
            now_rfc3339(),
            request.task_class,
            current.label(),
            request.level.label()
        );
        let body = format!(
            "- actor: owner-ui\n- task_class: {}\n- from: {}\n- to: {}\n- reason: {reason}\n",
            request.task_class,
            current.label(),
            request.level.label()
        );
        self.save_policy(&policy)?;
        self.append_ledger(&title, &body)?;
        self.snapshot()
    }

    pub fn record_evidence(&self, request: EvidenceRequest) -> Result<TrustSnapshot, TrustError> {
        let (policy, initialized) = self.load_policy()?;
        if !initialized {
            return Err(TrustError::InvalidPolicy(
                "先初始化 .trust/trust-policy.md".into(),
            ));
        }
        if policy.get(&request.task_class).is_none() {
            return Err(TrustError::UnknownTaskClass(request.task_class));
        }
        if request.claim.trim().is_empty() {
            return Err(TrustError::EvidenceIncomplete("claim"));
        }
        if request
            .commands
            .iter()
            .all(|command| command.trim().is_empty())
        {
            return Err(TrustError::EvidenceIncomplete("commands"));
        }
        if request.environment.trim().is_empty() {
            return Err(TrustError::EvidenceIncomplete("environment"));
        }
        if request.result.trim().is_empty() {
            return Err(TrustError::EvidenceIncomplete("result"));
        }
        if request.revision.trim().is_empty() {
            return Err(TrustError::EvidenceIncomplete("revision"));
        }
        let verdict = request.verdict.trim();
        if !matches!(
            verdict,
            "verified-local" | "review-required" | "blocked" | "incomplete"
        ) {
            return Err(TrustError::InvalidVerdict(verdict.to_string()));
        }
        let title = format!(
            "{} — evidence {} ({verdict})",
            now_rfc3339(),
            request.task_class
        );
        let commands = request
            .commands
            .iter()
            .map(|command| format!("  - {}", command.trim()))
            .collect::<Vec<_>>()
            .join("\n");
        let skipped = if request.skipped.is_empty() {
            "- skipped: none\n".to_string()
        } else {
            format!(
                "- skipped:\n{}\n",
                request
                    .skipped
                    .iter()
                    .map(|item| format!("  - {}", item.trim()))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        let body = format!(
            "- claim: {}\n- commands:\n{commands}\n- environment: {}\n- result: {}\n{skipped}- revision: {}\n- verdict: {verdict}\n",
            request.claim.trim(),
            request.environment.trim(),
            request.result.trim(),
            request.revision.trim()
        );
        self.append_ledger(&title, &body)?;
        self.snapshot()
    }

    pub fn approve_skill(&self, path: &Path) -> Result<TrustSnapshot, TrustError> {
        let relative = self.relative_skill_path(path)?;
        let text = fs::read_to_string(self.workspace.join(&relative))?;
        let mut skills = self.skill_records()?;
        skills.insert(
            relative.clone(),
            SkillTrust {
                path: relative.clone(),
                origin: "owner".into(),
                trusted_at: Some(now_rfc3339()),
                trusted_by: Some("owner-ui".into()),
                content_hash: Some(skill_content_hash(&text)),
            },
        );
        self.save_skill_records(&skills)?;
        let title = format!("{} — approve skill {}", now_rfc3339(), relative);
        self.append_ledger(
            &title,
            "- actor: owner-ui\n- origin: owner\n- approval: content-hash pinned\n",
        )?;
        self.snapshot()
    }

    pub fn revoke_skill(&self, path: &Path) -> Result<TrustSnapshot, TrustError> {
        let relative = self.relative_skill_path(path)?;
        let mut skills = self.skill_records()?;
        skills.remove(&relative);
        self.save_skill_records(&skills)?;
        let title = format!("{} — revoke skill {}", now_rfc3339(), relative);
        self.append_ledger(&title, "- actor: owner-ui\n- trust: revoked\n")?;
        self.snapshot()
    }

    pub fn skill_statuses(&self) -> Result<Vec<SkillStatus>, TrustError> {
        let records = self.skill_records()?;
        let mut statuses = Vec::new();
        for (relative, record) in records {
            let path = self.workspace.join(&relative);
            let current_hash = match fs::read_to_string(&path) {
                Ok(text) => skill_content_hash(&text),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(error) => return Err(error.into()),
            };
            let hash_matches = record
                .content_hash
                .as_deref()
                .is_some_and(|hash| hash == current_hash);
            statuses.push(SkillStatus {
                path: relative,
                origin: record.origin,
                trusted: record.trusted_at.is_some() && hash_matches,
                trusted_at: record.trusted_at,
                trusted_by: record.trusted_by,
                current_hash,
                recorded_hash: record.content_hash,
                hash_matches,
            });
        }
        statuses.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(statuses)
    }

    fn save_policy(&self, policy: &TrustPolicy) -> Result<(), TrustError> {
        fs::create_dir_all(self.trust_dir())?;
        write_atomic(&self.policy_path(), &render_policy(policy))?;
        Ok(())
    }

    fn append_ledger(&self, title: &str, body: &str) -> Result<(), TrustError> {
        fs::create_dir_all(self.trust_dir())?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.ledger_path())?;
        writeln!(file, "\n## {title}\n")?;
        write!(file, "{}", body.trim_end())?;
        writeln!(file)?;
        Ok(())
    }

    fn skill_records(&self) -> Result<BTreeMap<String, SkillTrust>, TrustError> {
        match fs::read_to_string(self.skills_path()) {
            Ok(text) => Ok(serde_json::from_str(&text)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn save_skill_records(&self, records: &BTreeMap<String, SkillTrust>) -> Result<(), TrustError> {
        fs::create_dir_all(self.trust_dir())?;
        write_atomic(&self.skills_path(), &serde_json::to_string_pretty(records)?)?;
        Ok(())
    }

    fn relative_skill_path(&self, path: &Path) -> Result<String, TrustError> {
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.workspace.join(path)
        };
        let canonical = candidate
            .canonicalize()
            .unwrap_or_else(|_| candidate.clone());
        let workspace = self
            .workspace
            .canonicalize()
            .unwrap_or_else(|_| self.workspace.clone());
        let relative = canonical
            .strip_prefix(&workspace)
            .map_err(|_| TrustError::SkillOutsideWorkspace(candidate.display().to_string()))?;
        if relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(TrustError::SkillOutsideWorkspace(
                candidate.display().to_string(),
            ));
        }
        Ok(relative.to_string_lossy().replace('\\', "/"))
    }
}

fn parse_policy(text: &str) -> Result<TrustPolicy, TrustError> {
    let block = text
        .split("```yaml")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .unwrap_or(text);
    let mut entries = Vec::new();
    for line in block.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("task_classes:")
            || line.starts_with("~~~")
        {
            continue;
        }
        let Some((id, rest)) = line.split_once(':') else {
            continue;
        };
        let id = id.trim();
        if id.is_empty() || !rest.contains("ceiling:") {
            continue;
        }
        let level_text = rest
            .split("ceiling:")
            .nth(1)
            .and_then(|value| value.split(',').next())
            .map(str::trim)
            .unwrap_or_default();
        let ceiling = TrustLevel::parse(level_text)?;
        let approvals = rest
            .split("approvals:")
            .nth(1)
            .and_then(|value| value.split('[').nth(1))
            .and_then(|value| value.split(']').next())
            .map(|value| {
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| value.trim_matches('"').trim_matches('\'').to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let label = DEFAULT_CLASSES
            .iter()
            .find(|class| class.id == id)
            .map(|class| class.label.to_string())
            .unwrap_or_else(|| id.to_string());
        entries.push(PolicyEntry {
            id: id.to_string(),
            label,
            ceiling,
            approvals,
        });
    }
    if entries.is_empty() {
        return Err(TrustError::InvalidPolicy(
            "找不到 task_classes 或任务类为空".into(),
        ));
    }
    Ok(TrustPolicy {
        task_classes: entries,
    })
}

fn render_policy(policy: &TrustPolicy) -> String {
    let mut text = String::from(
        "# Trust Policy\n\n\
         Autonomy is demonstrated capability, not aspiration. A project holds different levels\n\
         per task class, and levels are earned per class in this repository. They never transfer\n\
         from another project, model, or prompt.\n\n\
         Levels: L0 Assist · L1 Safe implementer · L2 Feedback-loop implementer ·\n\
         L3 Behavior verifier · L4 Bounded investigator · L5 Coordinated delivery ·\n\
         L6 Bounded automation · L7 Selective autonomy.\n\n\
         Advancement requires the nine-question gate in `.trust/ledger.md`. Weak, stale,\n\
         contradictory, or non-representative evidence means no advancement. Regressions,\n\
         verifier unreliability, relevant dependency/architecture changes, unverifiable\n\
         automation, or expired assessments trigger a downgrade.\n\n\
         ```yaml\n\
         task_classes:\n",
    );
    for entry in &policy.task_classes {
        let approvals = entry.approvals.join(", ");
        text.push_str(&format!(
            "  {:<24} {{ ceiling: {}, approvals: [{}] }}\n",
            format!("{}:", entry.id),
            entry.ceiling.label(),
            approvals
        ));
    }
    text.push_str(
        "```\n\n\
         A repo without running CI or a working verifier cannot hold L3 or above in any class,\n\
         regardless of history. Change this file only through the Trust Ladder UI or an explicit\n\
         owner-approved `trust.promote` / `trust.demote` call.\n",
    );
    text
}

fn parse_ledger(text: &str) -> Vec<LedgerEntry> {
    let mut entries = Vec::new();
    let mut title = String::new();
    let mut body = String::new();
    for line in text.lines() {
        if let Some(next_title) = line.strip_prefix("## ") {
            if !title.is_empty() {
                entries.push(LedgerEntry {
                    title: title.trim().to_string(),
                    body: body.trim().to_string(),
                });
            }
            title = next_title.trim().to_string();
            body.clear();
        } else if !title.is_empty() {
            body.push_str(line);
            body.push('\n');
        }
    }
    if !title.is_empty() {
        entries.push(LedgerEntry {
            title: title.trim().to_string(),
            body: body.trim().to_string(),
        });
    }
    entries
}

fn write_atomic(path: &Path, text: &str) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!(
        "{}.tmp",
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("tmp")
    ));
    fs::write(&temporary, text)?;
    fs::rename(temporary, path)
}

fn sha256(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Hash the skill's title and body, not its whole file. `skillmem` pins trust
/// to `_hash(title, body)` (`skillmem/storage.py:791-799`), so changing only
/// description/model/tools metadata does not revoke an approval. The JSON
/// frame keeps the two strings unambiguous, matching that implementation.
fn skill_content_hash(text: &str) -> String {
    let (title, body) = skill_content_parts(text);
    let framed = serde_json::to_string(&[title.as_str(), body])
        .expect("serializing two strings cannot fail");
    sha256(&framed)
}

fn skill_content_parts(text: &str) -> (String, &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let frontmatter = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"));
    let Some(rest) = frontmatter else {
        return (markdown_title(text).to_string(), text);
    };
    let Some(end) = rest.find("\n---") else {
        return (markdown_title(text).to_string(), text);
    };
    let metadata = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(['\r', '\n']);
    let title = metadata
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            matches!(key.trim(), "name" | "title").then(|| {
                value
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string()
            })
        })
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| markdown_title(body).to_string());
    (title, body)
}

fn markdown_title(text: &str) -> &str {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("# "))
        .map(str::trim)
        .unwrap_or("")
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (PathBuf, TrustStore) {
        let root = std::env::temp_dir().join(format!(
            "hiq-trust-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let store = TrustStore::new(&root);
        (root, store)
    }

    fn answers() -> Vec<String> {
        (1..=9).map(|index| format!("answer {index}")).collect()
    }

    #[test]
    fn default_policy_round_trips() {
        let text = render_policy(&TrustPolicy::conservative());
        let policy = parse_policy(&text).unwrap();
        assert_eq!(policy.task_classes.len(), 6);
        assert_eq!(
            policy.get("feature_work").unwrap().ceiling,
            TrustLevel::new(3).unwrap()
        );
    }

    #[test]
    fn promotion_requires_nine_answers_and_one_level() {
        let (root, store) = temp_store();
        store.ensure_initialized().unwrap();
        let error = store
            .promote(AdvancementRequest {
                task_class: "feature_work".into(),
                level: TrustLevel::new(4).unwrap(),
                answers: vec!["only one".into()],
                reason: String::new(),
                owner_confirmed: true,
                automation_acknowledged: false,
            })
            .unwrap_err();
        assert!(matches!(error, TrustError::NineAnswersRequired));
        let error = store
            .promote(AdvancementRequest {
                task_class: "feature_work".into(),
                level: TrustLevel::new(5).unwrap(),
                answers: answers(),
                reason: String::new(),
                owner_confirmed: true,
                automation_acknowledged: false,
            })
            .unwrap_err();
        assert!(matches!(error, TrustError::LevelSkip { .. }));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn promotion_updates_policy_and_ledger() {
        let (root, store) = temp_store();
        store.ensure_initialized().unwrap();
        let snapshot = store
            .promote(AdvancementRequest {
                task_class: "feature_work".into(),
                level: TrustLevel::new(4).unwrap(),
                answers: answers(),
                reason: "four clean runs".into(),
                owner_confirmed: true,
                automation_acknowledged: false,
            })
            .unwrap();
        assert_eq!(
            snapshot.policy.get("feature_work").unwrap().ceiling.as_u8(),
            4
        );
        assert!(snapshot
            .ledger
            .iter()
            .any(|entry| entry.title.contains("promote")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn l6_requires_automation_acknowledgement() {
        let (root, store) = temp_store();
        store.ensure_initialized().unwrap();
        let mut policy = store.load_policy().unwrap().0;
        policy.get_mut("docs_and_examples").unwrap().ceiling = TrustLevel::new(5).unwrap();
        store.save_policy(&policy).unwrap();
        let error = store
            .promote(AdvancementRequest {
                task_class: "docs_and_examples".into(),
                level: TrustLevel::new(6).unwrap(),
                answers: answers(),
                reason: String::new(),
                owner_confirmed: true,
                automation_acknowledged: false,
            })
            .unwrap_err();
        assert!(matches!(error, TrustError::AutomationNotAcknowledged));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn evidence_requires_commands_environment_result_and_revision() {
        let (root, store) = temp_store();
        store.ensure_initialized().unwrap();
        let error = store
            .record_evidence(EvidenceRequest {
                task_class: "feature_work".into(),
                claim: "works".into(),
                commands: vec!["cargo test".into()],
                environment: String::new(),
                result: "passed".into(),
                skipped: Vec::new(),
                revision: "abc123".into(),
                verdict: "verified-local".into(),
            })
            .unwrap_err();
        assert!(matches!(
            error,
            TrustError::EvidenceIncomplete("environment")
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn skill_trust_is_pinned_to_content_hash() {
        let (root, store) = temp_store();
        store.ensure_initialized().unwrap();
        let skill = root.join("SKILL.md");
        fs::write(
            &skill,
            "---\nname: review\ndescription: first\n---\n\n# Review\n\noriginal body\n",
        )
        .unwrap();
        let snapshot = store.approve_skill(Path::new("SKILL.md")).unwrap();
        assert!(snapshot.skills[0].trusted);

        fs::write(
            &skill,
            "---\nname: review\ndescription: metadata only\n---\n\n# Review\n\noriginal body\n",
        )
        .unwrap();
        let snapshot = store.snapshot().unwrap();
        assert!(snapshot.skills[0].trusted);
        assert!(snapshot.skills[0].hash_matches);

        fs::write(
            &skill,
            "---\nname: review\ndescription: metadata only\n---\n\n# Review\n\nchanged body\n",
        )
        .unwrap();
        let snapshot = store.snapshot().unwrap();
        assert!(!snapshot.skills[0].trusted);
        assert!(!snapshot.skills[0].hash_matches);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn skill_outside_workspace_is_rejected() {
        let (root, store) = temp_store();
        store.ensure_initialized().unwrap();
        let outside = root.parent().unwrap().join("outside-skill.md");
        fs::write(&outside, "x").unwrap();
        let error = store.approve_skill(&outside).unwrap_err();
        assert!(matches!(error, TrustError::SkillOutsideWorkspace(_)));
        let _ = fs::remove_file(outside);
        let _ = fs::remove_dir_all(root);
    }
}
