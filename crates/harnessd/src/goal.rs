//! Persistent goal mode (the capability Codex desktop calls "Goal").
//!
//! A goal is *project state*, not conversation state: it lives at
//! `<workspace>/.harness/goal.json` so switching sessions keeps the same
//! objective, and it survives a harnessd restart. The supervisor owns the
//! auto-continuation loop; this module only stores and validates the record.
//!
//! Safety comes from three independent stops:
//!   1. `status != active` (user pause / completion / explicit block)
//!   2. `auto_turns >= max_auto_turns` (hard ceiling, default 8)
//!   3. optional `token_budget` exhausted by reported usage
//!
//! The agent marks completion with a `GOAL_COMPLETE` line. That is self-report,
//! so the ceiling and budget are what actually bound the loop.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Complete,
    Blocked,
}

impl GoalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Complete => "complete",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub objective: String,
    pub status: GoalStatus,
    #[serde(default)]
    pub token_budget: Option<u64>,
    #[serde(default)]
    pub tokens_used: u64,
    #[serde(default)]
    pub auto_turns: u32,
    #[serde(default = "default_max_auto_turns")]
    pub max_auto_turns: u32,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_max_auto_turns() -> u32 {
    8
}

impl Goal {
    pub fn new(objective: impl Into<String>, token_budget: Option<u64>) -> Self {
        let max_auto_turns = std::env::var("HIQ_GOAL_MAX_TURNS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(default_max_auto_turns);
        Self {
            objective: objective.into(),
            status: GoalStatus::Active,
            token_budget,
            tokens_used: 0,
            auto_turns: 0,
            max_auto_turns,
            updated_at_ms: now_ms(),
        }
    }

    pub fn can_continue(&self) -> bool {
        if self.status != GoalStatus::Active {
            return false;
        }
        if self.auto_turns >= self.max_auto_turns {
            return false;
        }
        match self.token_budget {
            Some(budget) => self.tokens_used < budget,
            None => true,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "objective": self.objective,
            "status": self.status.as_str(),
            "tokenBudget": self.token_budget,
            "tokensUsed": self.tokens_used,
            "autoTurns": self.auto_turns,
            "maxAutoTurns": self.max_auto_turns,
        })
    }
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub struct GoalStore {
    path: PathBuf,
}

impl GoalStore {
    pub fn in_workspace(workspace: &Path) -> Self {
        Self {
            path: workspace.join(".harness").join("goal.json"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Missing file means "no goal", not an error. Corrupt file is an error:
    /// silently dropping a goal would restart the agent without its objective.
    pub fn load(&self) -> Result<Option<Goal>> {
        if !self.path.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&self.path)
            .with_context(|| format!("read goal {}", self.path.display()))?;
        let goal: Goal = serde_json::from_str(&text)
            .with_context(|| format!("parse goal {}", self.path.display()))?;
        Ok(Some(goal))
    }

    pub fn save(&self, goal: &Goal) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("create goal dir {}", dir.display()))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let body = serde_json::to_vec_pretty(goal)?;
        std::fs::write(&tmp, body).with_context(|| format!("write goal {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("replace goal {}", self.path.display()))?;
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                Err(error).with_context(|| format!("remove goal {}", self.path.display()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hiq-goal-{name}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_is_no_goal_but_corrupt_file_is_an_error() {
        let ws = temp_workspace("load");
        let store = GoalStore::in_workspace(&ws);
        assert!(store.load().unwrap().is_none());
        std::fs::create_dir_all(ws.join(".harness")).unwrap();
        std::fs::write(store.path(), "{not json").unwrap();
        assert!(store.load().is_err(), "a corrupt goal must not be ignored");
        std::fs::remove_dir_all(ws).ok();
    }

    #[test]
    fn round_trips_and_bounds_the_loop() {
        let ws = temp_workspace("round");
        let store = GoalStore::in_workspace(&ws);
        let mut goal = Goal::new("ship it", Some(100));
        assert!(goal.can_continue());
        goal.auto_turns = goal.max_auto_turns;
        assert!(!goal.can_continue(), "turn ceiling must stop the loop");

        let mut goal = Goal::new("ship it", Some(100));
        goal.tokens_used = 100;
        assert!(!goal.can_continue(), "budget ceiling must stop the loop");

        let mut goal = Goal::new("ship it", None);
        goal.status = GoalStatus::Paused;
        assert!(!goal.can_continue(), "pause must stop the loop");

        let goal = Goal::new("ship it", None);
        store.save(&goal).unwrap();
        assert_eq!(store.load().unwrap(), Some(goal));
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
        std::fs::remove_dir_all(ws).ok();
    }
}
