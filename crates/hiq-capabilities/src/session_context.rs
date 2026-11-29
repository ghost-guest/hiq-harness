//! The context every HIQ-created Dima session receives.
//!
//! Roles and memory are injected at the same boundary as Dima's
//! `session.create`, so the desktop bridge and the mobile gateway cannot
//! disagree about which persona or memory index a new session starts with.
//! Role files follow Deva; the memory split follows Deva's title index plus
//! on-demand body reads.

use std::{env, path::Path};

use thiserror::Error;

use crate::{
    memory::{MemoryError, MemoryStore},
    persona::{PersonaError, PersonaRuntime, PersonaStore},
};

#[derive(Debug, Error)]
pub enum SessionContextError {
    #[error("加载角色失败：{0}")]
    Persona(#[from] PersonaError),
    #[error("加载记忆失败：{0}")]
    Memory(#[from] MemoryError),
}

#[derive(Debug, Clone, Default)]
pub struct SessionContext {
    pub persona: Option<PersonaRuntime>,
    pub append_system_prompt: Option<String>,
}

/// Resolve `HIQ_PERSONA_ID` (when set by a launcher) or the persisted default
/// role, then join its prompt with the global/role/project memory index.
pub fn load(cwd: &Path) -> Result<SessionContext, SessionContextError> {
    load_with_persona(cwd, None)
}

/// Same as [`load`], but `persona_id` wins over `HIQ_PERSONA_ID`. `None` keeps
/// the launcher/default resolution so an `@` role is an explicit override
/// rather than a second, divergent default.
pub fn load_with_persona(
    cwd: &Path,
    persona_id: Option<&str>,
) -> Result<SessionContext, SessionContextError> {
    let selected = persona_id
        .map(str::to_string)
        .or_else(|| env::var("HIQ_PERSONA_ID").ok());
    let store = PersonaStore::from_env();
    store.ensure_builtins()?;
    let persona = store
        .active(selected.as_deref(), Some(cwd))?
        .map(|persona| persona.runtime());
    let mut sections = Vec::new();
    if let Some(persona) = &persona {
        sections.push(persona.append_system_prompt.clone());
    }
    if let Some(index) = MemoryStore::from_env().index_block(
        persona.as_ref().map(|persona| persona.id.as_str()),
        Some(cwd),
    )? {
        sections.push(index);
    }
    Ok(SessionContext {
        persona,
        append_system_prompt: (!sections.is_empty()).then(|| sections.join("\n\n")),
    })
}
