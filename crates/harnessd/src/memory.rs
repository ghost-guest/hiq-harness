//! L4 memory, wired into the desktop path.
//!
//! The rule (see `docs/HANDOFF.md` / IMPLEMENTATION.md): memory lives **inside
//! the project** (`.harness/memory.json`), never in the home directory, so it
//! travels with the repo and survives a machine change.
//!
//! The store itself is `harness-memory::project::ProjectMemory` — the exact
//! implementation the CLI uses. This module only answers "what should be
//! recalled for this prompt", because harnessd is the layer that knows the
//! session's workspace and the prompt text.

use std::path::Path;

/// How many entries are injected. Kept small on purpose: the block is sent once
/// as the first user-role message of a thread, then becomes ordinary history.
/// Five is what `crates/cli/src/exec.rs` uses for its own recall.
pub const RECALL_LIMIT: usize = 5;

/// Recall project memory relevant to `query`.
///
/// Returns `None` when the project has no memory file yet — a fresh project
/// must not pay for an empty `[项目记忆]` header on every turn.
///
/// This block must **not** be installed as the engine's `system_prompt`:
/// Codewhale sets `system_prompt_override` when that field is present, which
/// replaces its complete coding prompt, AGENTS.md, skills and built-in memory
/// assembly with this one block (verified in
/// `runtime_threads/manager.rs::synced_system_prompt`). It also makes the
/// prefix different for every thread. The caller sends it as the first user
/// message instead.
pub fn recall_block(workspace: &Path, query: &str) -> Option<String> {
    if query.trim().is_empty() {
        return None;
    }
    let dir = workspace.join(".harness");
    if !dir.join("memory.json").is_file() {
        return None;
    }
    let memory = harness_memory::project::ProjectMemory::open(&dir).ok()?;
    memory.recall_block(query, RECALL_LIMIT)
}
