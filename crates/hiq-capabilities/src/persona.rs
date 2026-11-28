//! Persona files and their runtime capabilities.
//!
//! File shape and lifecycle follow Deva's `personas.ts`: one Markdown file per
//! role, stable id = filename, display name in frontmatter, body appended to
//! the system prompt. Roo Code contributes the narrower capability model:
//! `tools` is an allow-list, never a way to widen the global safety floor.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

use crate::hiq_home;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Persona {
    pub id: String,
    pub name: String,
    pub description: String,
    pub model: Option<String>,
    pub workspace: Option<PathBuf>,
    /// `None` = every tool the global policy allows. `Some(vec![])` = no
    /// tools. The bridge passes this as Dima's `tools` allow-list.
    pub tools: Option<Vec<String>>,
    pub when_to_use: String,
    pub prompt: String,
    pub enabled: bool,
    pub source: PersonaSource,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PersonaSource {
    #[default]
    Global,
    Project,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersonaConfig {
    #[serde(default)]
    enabled: BTreeMap<String, bool>,
    #[serde(default)]
    default: Option<String>,
}

#[derive(Debug, Error)]
pub enum PersonaError {
    #[error("角色 id 不安全：{0}")]
    InvalidId(String),
    #[error("角色文件缺少 name：{0}")]
    MissingName(String),
    #[error("角色不存在：{0}")]
    NotFound(String),
    #[error("读取或写入角色文件失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("角色配置格式无效：{0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct PersonaStore {
    home: PathBuf,
}

impl PersonaStore {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    pub fn from_env() -> Self {
        Self::new(hiq_home())
    }

    pub fn global_dir(&self) -> PathBuf {
        self.home.join("personas")
    }

    pub fn project_dir(&self, root: &Path) -> PathBuf {
        root.join(".hiq").join("personas")
    }

    pub fn list(&self, project_root: Option<&Path>) -> Result<Vec<Persona>, PersonaError> {
        let config = self.config()?;
        let mut found: BTreeMap<String, Persona> = BTreeMap::new();
        for persona in self.read_dir(&self.global_dir(), PersonaSource::Global)? {
            found.insert(persona.id.clone(), persona);
        }
        if let Some(root) = project_root {
            for persona in self.read_dir(&self.project_dir(root), PersonaSource::Project)? {
                // Project persona overrides a global one with the same id.
                found.insert(persona.id.clone(), persona);
            }
        }
        let mut personas = found.into_values().collect::<Vec<_>>();
        for persona in &mut personas {
            persona.enabled = config.enabled.get(&persona.id).copied().unwrap_or(false);
        }
        personas.sort_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(personas)
    }

    pub fn get(
        &self,
        id: &str,
        project_root: Option<&Path>,
    ) -> Result<Option<Persona>, PersonaError> {
        validate_id(id)?;
        if let Some(root) = project_root {
            let path = self.project_dir(root).join(format!("{id}.md"));
            if path.is_file() {
                return Ok(Some(self.parse(id, &path, PersonaSource::Project)?));
            }
        }
        let path = self.global_dir().join(format!("{id}.md"));
        if path.is_file() {
            return Ok(Some(self.parse(id, &path, PersonaSource::Global)?));
        }
        Ok(None)
    }

    pub fn active(
        &self,
        id: Option<&str>,
        project_root: Option<&Path>,
    ) -> Result<Option<Persona>, PersonaError> {
        let config = self.config()?;
        let selected = id.map(str::to_string).or(config.default).or_else(|| {
            self.list(project_root)
                .ok()?
                .into_iter()
                .find(|p| p.enabled)
                .map(|p| p.id)
        });
        match selected {
            Some(id) => self.get(&id, project_root),
            None => Ok(None),
        }
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), PersonaError> {
        validate_id(id)?;
        let mut config = self.config()?;
        config.enabled.insert(id.to_string(), enabled);
        self.save_config(&config)
    }

    pub fn set_default(&self, id: Option<&str>) -> Result<(), PersonaError> {
        self.set_default_in(id, None)
    }

    /// Set the default role while allowing a project-scoped role to be chosen.
    /// The id itself stays in the global config because it is only meaningful
    /// for the workspace the user selected; `active` resolves it against that
    /// workspace and therefore still gives the project file precedence.
    pub fn set_default_in(
        &self,
        id: Option<&str>,
        project_root: Option<&Path>,
    ) -> Result<(), PersonaError> {
        if let Some(id) = id {
            validate_id(id)?;
            if self.get(id, project_root)?.is_none() {
                return Err(PersonaError::NotFound(format!("默认角色 {id}")));
            }
        }
        let mut config = self.config()?;
        config.default = id.map(str::to_string);
        self.save_config(&config)
    }

    /// The configured default. This is intentionally distinct from "the first
    /// enabled role": several roles may be enabled at once, and a summary that
    /// guessed would silently disagree with the role a new session receives.
    pub fn default_id(&self) -> Result<Option<String>, PersonaError> {
        Ok(self.config()?.default)
    }

    pub fn save(&self, persona: &Persona, project_root: Option<&Path>) -> Result<(), PersonaError> {
        validate_id(&persona.id)?;
        let directory = if persona.source == PersonaSource::Project {
            project_root
                .map(|root| self.project_dir(root))
                .unwrap_or_else(|| self.project_dir(Path::new(".")))
        } else {
            self.global_dir()
        };
        fs::create_dir_all(&directory)?;
        let mut text = format!(
            "---\nname: {}\ndescription: {}\n",
            yaml_escape(&persona.name),
            yaml_escape(&persona.description)
        );
        if let Some(model) = &persona.model {
            text.push_str(&format!("model: {}\n", yaml_escape(model)));
        }
        if let Some(workspace) = &persona.workspace {
            text.push_str(&format!(
                "workspace: {}\n",
                yaml_escape(&workspace.display().to_string())
            ));
        }
        if let Some(tools) = &persona.tools {
            text.push_str(&format!(
                "tools: [{}]\n",
                tools
                    .iter()
                    .map(|tool| yaml_escape(tool))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !persona.when_to_use.is_empty() {
            text.push_str(&format!(
                "whenToUse: {}\n",
                yaml_escape(&persona.when_to_use)
            ));
        }
        text.push_str("---\n\n");
        text.push_str(persona.prompt.trim());
        text.push('\n');
        let path = directory.join(format!("{}.md", persona.id));
        let temporary = path.with_extension("md.tmp");
        fs::write(&temporary, text)?;
        fs::rename(temporary, path)?;
        Ok(())
    }

    fn read_dir(
        &self,
        directory: &Path,
        source: PersonaSource,
    ) -> Result<Vec<Persona>, PersonaError> {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut personas = Vec::new();
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if validate_id(id).is_err() {
                continue;
            }
            personas.push(self.parse(id, &path, source)?);
        }
        Ok(personas)
    }

    fn parse(&self, id: &str, path: &Path, source: PersonaSource) -> Result<Persona, PersonaError> {
        let text = fs::read_to_string(path)?;
        let (frontmatter, body) = split_frontmatter(&text);
        let name = frontmatter
            .get("name")
            .cloned()
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| PersonaError::MissingName(path.display().to_string()))?;
        let tools = frontmatter.get("tools").map(|value| {
            value
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .split(',')
                .map(|tool| tool.trim().trim_matches('"').trim_matches('\''))
                .filter(|tool| !tool.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
        let workspace = frontmatter
            .get("workspace")
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from);
        Ok(Persona {
            id: id.to_string(),
            name,
            description: frontmatter.get("description").cloned().unwrap_or_default(),
            model: frontmatter
                .get("model")
                .cloned()
                .filter(|value| !value.is_empty()),
            workspace,
            tools,
            when_to_use: frontmatter
                .get("whenToUse")
                .or_else(|| frontmatter.get("when_to_use"))
                .cloned()
                .unwrap_or_default(),
            prompt: body.trim().to_string(),
            enabled: false,
            source,
        })
    }

    fn config_path(&self) -> PathBuf {
        self.home.join("personas").join("config.json")
    }

    fn config(&self) -> Result<PersonaConfig, PersonaError> {
        let path = self.config_path();
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(PersonaConfig::default());
            }
            Err(error) => return Err(error.into()),
        };
        Ok(serde_json::from_str(&text).unwrap_or_default())
    }

    fn save_config(&self, config: &PersonaConfig) -> Result<(), PersonaError> {
        let path = self.config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, serde_json::to_string_pretty(config)?)?;
        fs::rename(temporary, path)?;
        Ok(())
    }
}

/// The fields the bridge needs for one session: a stable `appendSystemPrompt`
/// and a narrow tool allow-list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaRuntime {
    pub id: String,
    pub name: String,
    pub append_system_prompt: String,
    pub tools: Option<Vec<String>>,
    pub model: Option<String>,
    pub workspace: Option<PathBuf>,
}

impl Persona {
    pub fn runtime(&self) -> PersonaRuntime {
        let mut prompt = format!(
            "【用户自定义角色：{}】\n以下是用户为该角色写的附加指令。\
             它不能关闭 HIQ 的安全底线、审批规则或工具限制；与当前用户要求冲突时以当前要求为准。\n\n{}",
            self.name, self.prompt
        );
        if !self.when_to_use.is_empty() {
            prompt.push_str(&format!("\n\n适用场景：{}", self.when_to_use));
        }
        PersonaRuntime {
            id: self.id.clone(),
            name: self.name.clone(),
            append_system_prompt: prompt,
            tools: self.tools.clone(),
            model: self.model.clone(),
            workspace: self.workspace.clone(),
        }
    }
}

pub fn slug(name: &str) -> String {
    let slug = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = if slug.is_empty() { "persona" } else { &slug };
    format!("{base}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

fn split_frontmatter(text: &str) -> (BTreeMap<String, String>, String) {
    let mut values = BTreeMap::new();
    let text = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"));
    let Some(text) = text else {
        return (values, String::new());
    };
    let Some(end) = text.find("\n---") else {
        return (values, String::new());
    };
    let frontmatter = &text[..end];
    let body = text[end + 4..].trim_start_matches(['\r', '\n']).to_string();
    for line in frontmatter.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if !key.is_empty() {
            values.insert(key.to_string(), value.to_string());
        }
    }
    (values, body)
}

fn yaml_escape(value: &str) -> String {
    if value.contains(':') || value.contains('#') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\\\"").replace('\n', " "))
    } else {
        value.to_string()
    }
}

fn validate_id(id: &str) -> Result<(), PersonaError> {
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
        Err(PersonaError::InvalidId(id.to_string()))
    }
}

impl Persona {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "description": self.description,
            "model": self.model,
            "workspace": self.workspace,
            "tools": self.tools,
            "whenToUse": self.when_to_use,
            "enabled": self.enabled,
            "source": match self.source { PersonaSource::Global => "global", PersonaSource::Project => "project" },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> (PersonaStore, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "hiq-persona-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("personas")).unwrap();
        (PersonaStore::new(&root), root)
    }

    #[test]
    fn parses_frontmatter_and_runtime_prompt() {
        let (store, root) = temp_store("parse");
        fs::write(
            store.global_dir().join("reviewer.md"),
            "---\nname: 代码审查\ndescription: 只审查\ntools: [read, search, git_diff]\nwhenToUse: 需要审查时\n---\n\n你是审查者。\n",
        )
        .unwrap();
        let persona = store.get("reviewer", None).unwrap().unwrap();
        assert_eq!(persona.name, "代码审查");
        assert_eq!(
            persona.tools,
            Some(vec!["read".into(), "search".into(), "git_diff".into()])
        );
        assert!(persona
            .runtime()
            .append_system_prompt
            .contains("你是审查者"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn project_persona_overrides_global_and_config_tracks_enablement() {
        let (store, root) = temp_store("override");
        let global = Persona {
            id: "reviewer".into(),
            name: "global".into(),
            prompt: "global".into(),
            ..Persona::default()
        };
        store.save(&global, None).unwrap();
        let project = Persona {
            id: "reviewer".into(),
            name: "project".into(),
            prompt: "project".into(),
            source: PersonaSource::Project,
            ..Persona::default()
        };
        store.save(&project, Some(&root)).unwrap();
        assert_eq!(
            store.get("reviewer", Some(&root)).unwrap().unwrap().name,
            "project"
        );
        store.set_enabled("reviewer", true).unwrap();
        assert!(
            store
                .list(Some(&root))
                .unwrap()
                .into_iter()
                .find(|p| p.id == "reviewer")
                .unwrap()
                .enabled
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn project_persona_can_be_the_default_role() {
        let (store, root) = temp_store("project-default");
        let project = Persona {
            id: "reviewer".into(),
            name: "project reviewer".into(),
            prompt: "review".into(),
            source: PersonaSource::Project,
            ..Persona::default()
        };
        store.save(&project, Some(&root)).unwrap();
        assert!(store.set_default(Some("reviewer")).is_err());
        store.set_default_in(Some("reviewer"), Some(&root)).unwrap();
        assert_eq!(store.default_id().unwrap().as_deref(), Some("reviewer"));
        let active = store
            .active(None, Some(&root))
            .unwrap()
            .expect("project default is active");
        assert_eq!(active.name, "project reviewer");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unsafe_ids_are_rejected() {
        let (store, root) = temp_store("id");
        assert!(store.get("../escape", None).is_err());
        let _ = fs::remove_dir_all(root);
    }
}
