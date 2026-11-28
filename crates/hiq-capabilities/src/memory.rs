//! HIQ long-term memory.
//!
//! Scope and budgets are copied from Deva's `memory.ts`:
//! - global and role: 100 entries, 4000-character title index
//! - project: 60 entries, 3000-character title index
//! - title 60 characters, body 1500 characters
//!
//! The index is the only memory text that enters the system prompt; bodies are
//! fetched by `memory_read`. That is the same split Deva uses to keep a growing
//! memory store from changing the cached prefix every turn.
//!
//! The three tiers follow Letta Code's core / deferred / recall split
//! (`letta-ai/letta-code` `src/agent/prompts/letta_root_memfs.md`): `core`
//! carries a body into every session, `index` only carries the title line, and
//! `archive` is never injected — it is listed on demand with `memory_read`.
//! All three share Deva's existing character budget, so adding a tier cannot
//! raise the per-session prompt cost.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

use crate::hiq_home;

pub const MEMORY_TITLE_MAX: usize = 60;
pub const MEMORY_BODY_MAX: usize = 1500;
pub const MEMORY_MAX_ENTRIES: usize = 100;
pub const MEMORY_INDEX_BUDGET: usize = 4000;
pub const PROJECT_MEMORY_MAX_ENTRIES: usize = 60;
pub const PROJECT_MEMORY_INDEX_BUDGET: usize = 3000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryTier {
    Core,
    #[default]
    Index,
    Archive,
}

impl MemoryTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::Core => "核心",
            Self::Index => "索引",
            Self::Archive => "归档",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "core" => Some(Self::Core),
            "index" => Some(Self::Index),
            "archive" => Some(Self::Archive),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryType {
    User,
    Feedback,
    Project,
    Reference,
}

impl MemoryType {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "用户",
            Self::Feedback => "做事方式",
            Self::Project => "进展",
            Self::Reference => "资料",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "feedback" => Some(Self::Feedback),
            "project" => Some(Self::Project),
            "reference" => Some(Self::Reference),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryScope {
    Global,
    Role { persona_id: String },
    Project { root: PathBuf },
}

impl MemoryScope {
    fn prefix(&self) -> &'static str {
        match self {
            Self::Global => "m_",
            Self::Role { .. } => "r_",
            Self::Project { .. } => "p_",
        }
    }

    fn max_entries(&self) -> usize {
        match self {
            Self::Project { .. } => PROJECT_MEMORY_MAX_ENTRIES,
            _ => MEMORY_MAX_ENTRIES,
        }
    }

    fn budget(&self) -> usize {
        match self {
            Self::Project { .. } => PROJECT_MEMORY_INDEX_BUDGET,
            _ => MEMORY_INDEX_BUDGET,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Global => "全局记忆".into(),
            Self::Role { persona_id } => format!("角色记忆（{persona_id}）"),
            Self::Project { root } => format!("项目记忆（{}）", root.display()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: MemoryType,
    #[serde(default)]
    pub tier: MemoryTier,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MemoryFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: Vec<MemoryEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct MemoryInput {
    pub kind: Option<MemoryType>,
    pub tier: Option<MemoryTier>,
    pub title: Option<String>,
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryWrite {
    pub entry: MemoryEntry,
    pub created: bool,
}

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0} 的索引总量已达上限（写入后 {1} 字，上限 {2}）")]
    Budget(String, usize, usize),
    #[error("{0} 已满（上限 {1} 条）")]
    Full(String, usize),
    #[error("不存在 id 为 {0} 的记忆")]
    NotFound(String),
    #[error("已有同标题的记忆（id={0}）：同一主题请带这个 id 更新")]
    Duplicate(String),
    #[error("记忆内容包含敏感信息：{0}")]
    Secret(String),
    #[error("读取或写入记忆文件失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("记忆文件格式无效：{0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct MemoryStore {
    home: PathBuf,
}

impl MemoryStore {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    pub fn from_env() -> Self {
        Self::new(hiq_home())
    }

    pub fn path(&self, scope: &MemoryScope) -> PathBuf {
        match scope {
            MemoryScope::Global => self.home.join("memory").join("global.json"),
            MemoryScope::Role { persona_id } => self
                .home
                .join("personas")
                .join(persona_id)
                .join("memory.json"),
            MemoryScope::Project { root } => root.join(".hiq").join("memory.json"),
        }
    }

    pub fn list(&self, scope: &MemoryScope) -> Result<Vec<MemoryEntry>, MemoryError> {
        if let MemoryScope::Role { persona_id } = scope {
            validate_id(persona_id)?;
        }
        let path = self.path(scope);
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let file: MemoryFile = serde_json::from_str(&text)?;
        Ok(file.entries)
    }

    pub fn read(
        &self,
        ids: &[String],
        role_id: Option<&str>,
        project_root: Option<&Path>,
    ) -> Result<Vec<(String, MemoryEntry)>, MemoryError> {
        let scopes = [
            Some(MemoryScope::Global),
            role_id.map(|persona_id| MemoryScope::Role {
                persona_id: persona_id.to_string(),
            }),
            project_root.map(|root| MemoryScope::Project {
                root: root.to_path_buf(),
            }),
        ];
        let mut found = Vec::new();
        for id in ids {
            let scope =
                scope_for_id(id, &scopes).ok_or_else(|| MemoryError::NotFound(id.clone()))?;
            if let Some(entry) = self.list(scope)?.into_iter().find(|entry| &entry.id == id) {
                found.push((scope.label(), entry));
            }
        }
        Ok(found)
    }

    pub fn write(
        &self,
        scope: &MemoryScope,
        id: Option<&str>,
        input: MemoryInput,
    ) -> Result<MemoryWrite, MemoryError> {
        self.write_at(scope, id, input, now_ms())
    }

    pub fn delete(
        &self,
        scope: &MemoryScope,
        id: &str,
    ) -> Result<Option<MemoryEntry>, MemoryError> {
        let mut entries = self.list(scope)?;
        let Some(index) = entries.iter().position(|entry| entry.id == id) else {
            return Ok(None);
        };
        let removed = entries.remove(index);
        self.save(scope, &entries)?;
        Ok(Some(removed))
    }

    pub fn index_block(
        &self,
        role_id: Option<&str>,
        project_root: Option<&Path>,
    ) -> Result<Option<String>, MemoryError> {
        let mut sections = Vec::new();
        let scopes = [
            Some(MemoryScope::Global),
            role_id.map(|persona_id| MemoryScope::Role {
                persona_id: persona_id.to_string(),
            }),
            project_root.map(|root| MemoryScope::Project {
                root: root.to_path_buf(),
            }),
        ];
        for scope in scopes.into_iter().flatten() {
            let entries = self.list(&scope)?;
            if entries.is_empty() {
                continue;
            }
            sections.push(render_scope(&scope, &entries));
        }
        if sections.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!(
            "{}\n{}",
            memory_rules(role_id, project_root.is_some()),
            sections.join("\n\n")
        )))
    }

    fn write_at(
        &self,
        scope: &MemoryScope,
        id: Option<&str>,
        input: MemoryInput,
        now: i64,
    ) -> Result<MemoryWrite, MemoryError> {
        if let MemoryScope::Role { persona_id } = scope {
            validate_id(persona_id)?;
        }
        let mut entries = self.list(scope)?;
        let hit = id.and_then(|id| entries.iter().position(|entry| entry.id == id));
        if id.is_some() && hit.is_none() {
            return Err(MemoryError::NotFound(id.unwrap_or_default().into()));
        }
        let kind = input
            .kind
            .or_else(|| hit.map(|index| entries[index].kind))
            .ok_or_else(|| MemoryError::Invalid("缺少有效的类型 type".into()))?;
        let tier = input
            .tier
            .or_else(|| hit.map(|index| entries[index].tier))
            .unwrap_or_default();
        let title = normalize_title(
            input
                .title
                .as_deref()
                .or_else(|| hit.map(|index| entries[index].title.as_str()))
                .unwrap_or_default(),
        );
        let body = normalize_body(
            input
                .body
                .as_deref()
                .or_else(|| hit.map(|index| entries[index].body.as_str()))
                .unwrap_or_default(),
        );
        if title.is_empty() {
            return Err(MemoryError::Invalid("记忆标题为空".into()));
        }
        if chars(&title) > MEMORY_TITLE_MAX {
            return Err(MemoryError::Invalid(format!(
                "标题过长（{} 字，上限 {MEMORY_TITLE_MAX}）",
                chars(&title)
            )));
        }
        if chars(&body) > MEMORY_BODY_MAX {
            return Err(MemoryError::Invalid(format!(
                "正文过长（{} 字，上限 {MEMORY_BODY_MAX}）",
                chars(&body)
            )));
        }
        if let Some(secret) = contains_secret(&format!("{title}\n{body}")) {
            return Err(MemoryError::Secret(secret.into()));
        }
        let twin = entries
            .iter()
            .enumerate()
            .find(|(index, entry)| Some(*index) != hit && entry.title.eq_ignore_ascii_case(&title));
        if let Some((_index, twin)) = twin {
            if hit.is_none() && twin.kind == kind && twin.body == body {
                return Ok(MemoryWrite {
                    entry: twin.clone(),
                    created: false,
                });
            }
            return Err(MemoryError::Duplicate(twin.id.clone()));
        }
        let current_line = hit.map(|index| rendered_chars(&entries[index]));
        let next_line = rendered_chars(&MemoryEntry {
            id: id.unwrap_or("m_00000000").to_string(),
            kind,
            tier,
            title: title.clone(),
            body: body.clone(),
            created_at: 0,
            updated_at: 0,
        });
        if let Some(index) = hit {
            let used = entries
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(_, entry)| rendered_chars(entry))
                .sum::<usize>()
                + next_line;
            let grew = current_line.is_some_and(|current| next_line > current);
            if used > scope.budget() && grew {
                return Err(MemoryError::Budget(scope.label(), used, scope.budget()));
            }
            let entry = &mut entries[index];
            entry.kind = kind;
            entry.tier = tier;
            entry.title = title;
            entry.body = body;
            entry.updated_at = now;
            let entry = entry.clone();
            self.save(scope, &entries)?;
            return Ok(MemoryWrite {
                entry,
                created: false,
            });
        }
        if entries.len() >= scope.max_entries() {
            return Err(MemoryError::Full(scope.label(), scope.max_entries()));
        }
        let id = new_id(scope, &entries);
        let entry = MemoryEntry {
            id: id.clone(),
            kind,
            tier,
            title,
            body,
            created_at: now,
            updated_at: now,
        };
        let used = entries.iter().map(rendered_chars).sum::<usize>() + rendered_chars(&entry);
        if used > scope.budget() {
            return Err(MemoryError::Budget(scope.label(), used, scope.budget()));
        }
        entries.push(entry.clone());
        self.save(scope, &entries)?;
        Ok(MemoryWrite {
            entry,
            created: true,
        })
    }

    fn save(&self, scope: &MemoryScope, entries: &[MemoryEntry]) -> Result<(), MemoryError> {
        let path = self.path(scope);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let previous = fs::read(&path).ok();
        if let Some(previous) = previous {
            let backup_dir = path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("memory-backups");
            fs::create_dir_all(&backup_dir)?;
            let stamp = now_ms();
            fs::write(backup_dir.join(format!("memory-v1-{stamp}.json")), previous)?;
        }
        let text = serde_json::to_string_pretty(&json!({
            "version": 2,
            "entries": entries,
        }))?;
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, text)?;
        fs::rename(&temporary, &path)?;
        Ok(())
    }
}

pub fn format_line(entry: &MemoryEntry) -> String {
    format!("- [{}] {} · {}", entry.id, entry.kind.label(), entry.title)
}

/// Core entries are the only ones whose body enters the prompt. Indenting the
/// body keeps it visually attached to its id without inventing a second
/// serialization format.
fn format_core(entry: &MemoryEntry) -> String {
    let body = entry.body.replace('\n', "\n  ");
    format!(
        "- [{}] {} · {}\n  {}",
        entry.id,
        entry.kind.label(),
        entry.title,
        body
    )
}

/// Character cost of an entry in the injected prompt. Archive entries cost
/// nothing because they are never rendered; this is what the write-time budget
/// check has to use, otherwise promoting an entry to `core` would silently
/// exceed Deva's index budget.
fn rendered_chars(entry: &MemoryEntry) -> usize {
    match entry.tier {
        MemoryTier::Core => chars(&format_core(entry)),
        MemoryTier::Index => chars(&format_line(entry)),
        MemoryTier::Archive => 0,
    }
}

fn render_scope(scope: &MemoryScope, entries: &[MemoryEntry]) -> String {
    let budget = scope.budget();
    let mut lines = Vec::new();
    let mut used = 0;
    let mut omitted = 0;

    // Core first: it is the tier the user explicitly asked to keep resident.
    // If a body cannot fit, degrade that entry to its title line rather than
    // dropping it — losing an id is worse than losing its prose.
    for entry in entries
        .iter()
        .filter(|entry| entry.tier == MemoryTier::Core)
    {
        let rendered = format_core(entry);
        if used + chars(&rendered) <= budget {
            used += chars(&rendered);
            lines.push(rendered);
            continue;
        }
        let line = format_line(entry);
        if used + chars(&line) <= budget {
            used += chars(&line);
            lines.push(line);
        } else {
            omitted += 1;
        }
    }

    for entry in entries
        .iter()
        .filter(|entry| entry.tier == MemoryTier::Index)
    {
        let line = format_line(entry);
        if used + chars(&line) <= budget {
            used += chars(&line);
            lines.push(line);
        } else {
            omitted += 1;
        }
    }

    let archive = entries
        .iter()
        .filter(|entry| entry.tier == MemoryTier::Archive)
        .count();
    let mut section = format!("【{}】", scope.label());
    if !lines.is_empty() {
        section.push('\n');
        section.push_str(&lines.join("\n"));
    }
    if omitted > 0 {
        section.push_str(&format!(
            "\n（另有 {omitted} 条超出索引预算未列出，可用 memory_read 查看全部。）"
        ));
    }
    if archive > 0 {
        section.push_str(&format!(
            "\n（另有 {archive} 条归档记忆未注入；memory_read 不带 ids 时加 tier=\"archive\" 可列出。）"
        ));
    }
    section
}

pub fn scope_kind(id: &str) -> Option<&'static str> {
    if id.starts_with("m_") {
        Some("global")
    } else if id.starts_with("r_") {
        Some("role")
    } else if id.starts_with("p_") {
        Some("project")
    } else {
        None
    }
}

pub fn normalize_title(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn normalize_body(value: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in value.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

fn memory_rules(role_id: Option<&str>, has_project: bool) -> String {
    let role = role_id.unwrap_or("默认");
    format!(
        "【长期记忆】你有全局记忆、角色记忆（{role}）{}。\n\
         记忆分三层：core 常驻正文、index 只列标题、archive 不注入（只按需列标题）。\
         下面的方括号里是记忆 id；需要正文时调用 memory_read 带 ids 读取，\
         写入或更新调用 memory_write（用 tier 指定层，默认 index），删除调用 memory_delete。\n\
         core 只放每次对话都必须遵守的稳定偏好，正文会占用固定的 4000/3000 字预算；\
         普通事实用 index，过时但可能还要查的用 archive。\n\
         记到哪一层：对所有人都成立 → global；只对当前角色成立 → role；只对当前项目成立 → project。\n\
         标题只能是一句话，正文不超过 {MEMORY_BODY_MAX} 字；不得记录密码、密钥、令牌等敏感信息或一次性任务细节。\n\
         记忆可能过时：用到其中提到的文件、命令、路径前先核实；与用户当前要求或代码现状冲突时以现状为准。",
        if has_project { "和项目记忆" } else { "" }
    )
}

fn scope_for_id<'a>(id: &str, scopes: &'a [Option<MemoryScope>]) -> Option<&'a MemoryScope> {
    let kind = scope_kind(id)?;
    scopes.iter().flatten().find(|scope| match (kind, scope) {
        ("global", MemoryScope::Global) => true,
        ("role", MemoryScope::Role { .. }) => true,
        ("project", MemoryScope::Project { .. }) => true,
        _ => false,
    })
}

fn validate_id(id: &str) -> Result<(), MemoryError> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
        && id != "."
        && id != "..";
    if valid {
        Ok(())
    } else {
        Err(MemoryError::Invalid(format!("角色 id 不安全：{id}")))
    }
}

fn new_id(scope: &MemoryScope, entries: &[MemoryEntry]) -> String {
    loop {
        let id = format!(
            "{}{}",
            scope.prefix(),
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
        if !entries.iter().any(|entry| entry.id == id) {
            return id;
        }
    }
}

fn chars(value: &str) -> usize {
    value.chars().count()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn contains_secret(text: &str) -> Option<&'static str> {
    const PATTERNS: &[(&str, &str)] = &[
        ("-----BEGIN", "PEM 私钥"),
        ("sk-", "API key"),
        ("ghp_", "GitHub token"),
        ("gho_", "GitHub OAuth"),
        ("AKIA", "AWS access key"),
        ("xoxb-", "Slack token"),
        ("xoxp-", "Slack token"),
        ("api_key=", "裸露的 api_key"),
        ("apikey=", "裸露的 apikey"),
        ("Bearer ", "bearer token"),
        ("password=", "裸露的密码"),
    ];
    PATTERNS
        .iter()
        .find(|(pattern, _)| text.contains(pattern))
        .map(|(_, label)| *label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> (MemoryStore, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "hiq-memory-{name}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        (MemoryStore::new(&root), root)
    }

    #[test]
    fn writes_reads_and_deletes_with_scope_prefixes() {
        let (store, root) = temp_store("crud");
        let global = MemoryScope::Global;
        let role = MemoryScope::Role {
            persona_id: "reviewer".into(),
        };
        let project = MemoryScope::Project { root: root.clone() };
        let global_write = store
            .write(
                &global,
                None,
                MemoryInput {
                    kind: Some(MemoryType::User),
                    tier: None,
                    title: Some("用户偏好中文回复".into()),
                    body: Some("默认中文，代码用英文".into()),
                },
            )
            .unwrap();
        assert!(global_write.entry.id.starts_with("m_"));
        let role_write = store
            .write(
                &role,
                None,
                MemoryInput {
                    kind: Some(MemoryType::Feedback),
                    tier: None,
                    title: Some("审查先看边界".into()),
                    body: Some("先检查空值和并发".into()),
                },
            )
            .unwrap();
        assert!(role_write.entry.id.starts_with("r_"));
        let project_write = store
            .write(
                &project,
                None,
                MemoryInput {
                    kind: Some(MemoryType::Project),
                    tier: None,
                    title: Some("桌面层使用 Dima".into()),
                    body: Some("Dima 是权威会话内核".into()),
                },
            )
            .unwrap();
        assert!(project_write.entry.id.starts_with("p_"));

        let read = store
            .read(
                &[
                    global_write.entry.id.clone(),
                    role_write.entry.id.clone(),
                    project_write.entry.id.clone(),
                ],
                Some("reviewer"),
                Some(&root),
            )
            .unwrap();
        assert_eq!(read.len(), 3);
        assert!(store
            .index_block(Some("reviewer"), Some(&root))
            .unwrap()
            .is_some());
        assert_eq!(store.list(&global).unwrap().len(), 1);
        assert!(store
            .delete(&global, &global_write.entry.id)
            .unwrap()
            .is_some());
        assert!(store.list(&global).unwrap().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_secrets_and_oversized_titles() {
        let (store, root) = temp_store("guard");
        let scope = MemoryScope::Global;
        assert!(matches!(
            store.write(
                &scope,
                None,
                MemoryInput {
                    kind: Some(MemoryType::User),
                    tier: None,
                    title: Some("token".into()),
                    body: Some("Bearer abcdef".into()),
                },
            ),
            Err(MemoryError::Secret(_))
        ));
        assert!(matches!(
            store.write(
                &scope,
                None,
                MemoryInput {
                    kind: Some(MemoryType::User),
                    tier: None,
                    title: Some("x".repeat(MEMORY_TITLE_MAX + 1)),
                    body: None,
                },
            ),
            Err(MemoryError::Invalid(_))
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn duplicate_title_requires_update_by_id() {
        let (store, root) = temp_store("duplicate");
        let scope = MemoryScope::Global;
        let first = store
            .write(
                &scope,
                None,
                MemoryInput {
                    kind: Some(MemoryType::Project),
                    tier: None,
                    title: Some("同一主题".into()),
                    body: Some("一".into()),
                },
            )
            .unwrap();
        assert!(matches!(
            store.write(
                &scope,
                None,
                MemoryInput {
                    kind: Some(MemoryType::Project),
                    tier: None,
                    title: Some("同一主题".into()),
                    body: Some("二".into()),
                },
            ),
            Err(MemoryError::Duplicate(_))
        ));
        let updated = store
            .write(
                &scope,
                Some(&first.entry.id),
                MemoryInput {
                    body: Some("二".into()),
                    ..MemoryInput::default()
                },
            )
            .unwrap();
        assert!(!updated.created);
        assert_eq!(updated.entry.body, "二");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn project_index_stops_at_its_budget() {
        let (store, root) = temp_store("budget");
        let scope = MemoryScope::Project { root: root.clone() };
        let entries = (0..PROJECT_MEMORY_MAX_ENTRIES)
            .map(|index| MemoryEntry {
                id: format!("p_{index:08}"),
                kind: MemoryType::Project,
                tier: MemoryTier::Index,
                title: format!("entry {index:03} {}", "x".repeat(50)),
                body: "body".into(),
                created_at: 1,
                updated_at: 1,
            })
            .collect::<Vec<_>>();
        store.save(&scope, &entries).unwrap();
        let block = store.index_block(None, Some(&root)).unwrap().unwrap();
        assert!(block.contains("超出索引预算"));
        // The block includes the fixed rules preamble; the budget only governs
        // the scope section. Assert the part the budget actually controls.
        let section = block.split("【项目记忆").nth(1).expect("project section");
        assert!(chars(section) < PROJECT_MEMORY_INDEX_BUDGET + 300);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn tiers_control_what_enters_the_prompt() {
        let (store, root) = temp_store("tiers");
        let scope = MemoryScope::Global;
        let core = store
            .write(
                &scope,
                None,
                MemoryInput {
                    kind: Some(MemoryType::User),
                    tier: Some(MemoryTier::Core),
                    title: Some("始终用中文".into()),
                    body: Some("代码和命令保持英文。".into()),
                },
            )
            .unwrap();
        let index = store
            .write(
                &scope,
                None,
                MemoryInput {
                    kind: Some(MemoryType::Project),
                    tier: Some(MemoryTier::Index),
                    title: Some("当前底座是 Dima".into()),
                    body: Some("正文只在需要时读取。".into()),
                },
            )
            .unwrap();
        let archive = store
            .write(
                &scope,
                None,
                MemoryInput {
                    kind: Some(MemoryType::Reference),
                    tier: Some(MemoryTier::Archive),
                    title: Some("旧版引擎路径".into()),
                    body: Some("/old/engine".into()),
                },
            )
            .unwrap();
        let block = store.index_block(None, Some(&root)).unwrap().unwrap();
        assert!(block.contains("代码和命令保持英文。"));
        assert!(block.contains(&core.entry.id));
        assert!(block.contains(&index.entry.id));
        assert!(!block.contains(&archive.entry.id));
        assert!(block.contains("归档记忆未注入"));
        let _ = fs::remove_dir_all(root);
    }
}
