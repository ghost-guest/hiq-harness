//! 记忆的持久化与注入（CLI 侧的入口）。
//!
//! 实现在 `harness-memory::project`：桌面端的 harnessd 也要用同一套规则，
//! 而 harnessd 不依赖 CLI。这里只做再导出，保证既有调用点一行都不用改。

pub use harness_memory::project::ProjectMemory;
