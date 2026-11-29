//! 仓库级 lint：把踩过的坑变成会红的规则。
//!
//! 不是风格检查，是**事故检查**——每一条都对应一次真实故障。
use std::{collections::HashSet, fs, path::Path, process::Command};

fn sh(cmd: &str) -> String {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(cmd)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
struct AddedLine {
    path: String,
    line: usize,
    text: String,
}

fn added_lines(root: &Path) -> Result<Vec<AddedLine>, String> {
    let diff = Command::new("git")
        .current_dir(root)
        .args([
            "diff",
            "--unified=0",
            "--no-color",
            "--no-ext-diff",
            "HEAD",
            "--",
            "*.rs",
            "*.go",
        ])
        .output()
        .map_err(|error| format!("无法运行 git diff：{error}"))?;
    if !diff.status.success() {
        return Err(String::from_utf8_lossy(&diff.stderr).trim().to_string());
    }

    let mut lines = Vec::new();
    let mut path = String::new();
    let mut new_line = 0usize;
    for line in String::from_utf8_lossy(&diff.stdout).lines() {
        if let Some(next) = line.strip_prefix("+++ b/") {
            path = next.to_string();
            continue;
        }
        if let Some(header) = line.strip_prefix("@@") {
            new_line = header
                .split('+')
                .nth(1)
                .and_then(|value| value.split(',').next())
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(0);
            continue;
        }
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if let Some(text) = line.strip_prefix('+') {
            if !path.is_empty() && !ignored_path(&path) && !is_test_line(root, &path, new_line) {
                lines.push(AddedLine {
                    path: path.clone(),
                    line: new_line,
                    text: text.to_string(),
                });
            }
            new_line += 1;
        } else if !line.starts_with('-') && !line.starts_with('\\') {
            new_line += 1;
        }
    }

    let untracked = Command::new("git")
        .current_dir(root)
        .args([
            "ls-files",
            "--others",
            "--exclude-standard",
            "--",
            "*.rs",
            "*.go",
        ])
        .output()
        .map_err(|error| format!("无法列出未跟踪源码：{error}"))?;
    if !untracked.status.success() {
        return Err(String::from_utf8_lossy(&untracked.stderr)
            .trim()
            .to_string());
    }
    for path in String::from_utf8_lossy(&untracked.stdout)
        .lines()
        .filter(|path| !ignored_path(path))
    {
        let text = fs::read_to_string(root.join(path))
            .map_err(|error| format!("读取 {path} 失败：{error}"))?;
        for (index, line) in text.lines().enumerate() {
            let number = index + 1;
            if !is_test_line(root, path, number) {
                lines.push(AddedLine {
                    path: path.to_string(),
                    line: number,
                    text: line.to_string(),
                });
            }
        }
    }
    Ok(lines)
}

fn ignored_path(path: &str) -> bool {
    path.starts_with("vendor/")
        || path.starts_with("apps/orbit/vendor/")
        || path.starts_with("target/")
        || path.starts_with("apps/orbit/target/")
        || path.starts_with("bench/fixtures/")
        || path == "crates/xtask/src/lint.rs"
}

fn is_test_line(root: &Path, path: &str, line: usize) -> bool {
    if path.split('/').any(|component| component == "tests") {
        return true;
    }
    let Ok(text) = fs::read_to_string(root.join(path)) else {
        return false;
    };
    text.lines()
        .position(|candidate| candidate.trim() == "#[cfg(test)]")
        .is_some_and(|start| line > start)
}

fn allowed_families(lines: &[AddedLine]) -> HashSet<String> {
    let mut allowed = HashSet::new();
    for line in lines {
        let Some(rest) = line.text.split("write-quality-lint-allow:").nth(1) else {
            continue;
        };
        let Some((family, reason)) = rest.split_once('—').or_else(|| rest.split_once(" - "))
        else {
            continue;
        };
        if !family.trim().is_empty() && !reason.trim().is_empty() {
            allowed.insert(family.trim().to_string());
        }
    }
    allowed
}

fn is_comment(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("//") || text.starts_with("/*") || text.starts_with('*')
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let haystack = haystack.to_ascii_lowercase();
    let needle = needle.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(found) = haystack[offset..].find(&needle) {
        let start = offset + found;
        let end = start + needle.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        if before.is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
            && after.is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
        {
            return true;
        }
        offset = end;
    }
    false
}

fn quality_problems(lines: &[AddedLine]) -> Vec<String> {
    let allowed = allowed_families(lines);
    let mut problems = Vec::new();
    for line in lines {
        let location = format!("{}:{}", line.path, line.line);
        let comment = is_comment(&line.text);
        let excuse = comment
            && (["todo", "fixme", "workaround", "for now", "hack"]
                .iter()
                .any(|needle| contains_word(&line.text, needle))
                || (contains_word(&line.text, "temporary")
                    && ["until", "workaround", "fix", "patch", "hack"]
                        .iter()
                        .any(|needle| contains_word(&line.text, needle)))
                || ["先这样", "临时方案", "临时兼容", "绕过去"]
                    .iter()
                    .any(|needle| line.text.contains(needle)));
        if excuse && !allowed.contains("comment-excuse") {
            problems.push(format!(
                "{location} 新增注释是借口/临时标记：{}（改成原因锚点或删除）",
                line.text.trim()
            ));
        }
        let error_source = [
            "read_to_string",
            ".parse",
            ".output()",
            ".status()",
            ".wait()",
            ".join()",
            ".run(",
            ".request(",
            ".query(",
            ".execute(",
            ".send(",
            ".load(",
        ]
        .iter()
        .any(|needle| line.text.contains(needle));
        if line.text.contains("unwrap_or_default()")
            && error_source
            && !allowed.contains("error-swallow")
        {
            problems.push(format!(
                "{location} 用 unwrap_or_default() 吞掉错误：{}",
                line.text.trim()
            ));
        }
        if line.text.contains("is_some()")
            && line.text.contains(".unwrap()")
            && !allowed.contains("is-some-unwrap")
        {
            problems.push(format!(
                "{location} is_some() 后紧跟 unwrap()：{}",
                line.text.trim()
            ));
        }
        if line.text.contains("let _ =")
            && (line.text.contains(".join()")
                || line.text.contains(".wait()")
                || line.text.contains(".kill()"))
            && !allowed.contains("ignored-process-result")
        {
            problems.push(format!(
                "{location} 忽略进程结果：{}（至少记录失败原因）",
                line.text.trim()
            ));
        }
    }
    problems
}

pub fn run(root: &Path) -> i32 {
    let mut problems: Vec<String> = Vec::new();

    // 规则 1：建线程必须显式给 auto_approve。
    //
    // 事故：不显式给 → 引擎默认 false → 模型一调工具就发 approval.required
    // 然后一直等，回合永远 in_progress，界面显示"已工作 0s"，后续消息排队。
    let engine = std::fs::read_to_string(root.join("crates/harnessd/src/http_engine.rs"))
        .unwrap_or_default();
    let body_fn = engine
        .find("fn thread_body(&self) -> Value {")
        .map(|i| &engine[i..(i + 1200).min(engine.len())])
        .unwrap_or("");
    // 只认**赋值语句**：注释里出现 auto_approve 不算数
    //（第一版就是这么被自己的注释骗过去的）。
    if !body_fn.contains("body[\"auto_approve\"]") {
        problems.push(
            "http_engine::thread_body() 没有兜底 auto_approve：引擎会默认 false，\
             工具一调用就无限等审批（回合永不闭合）"
                .to_string(),
        );
    }

    // 规则 2：订阅必须跟着线程走（单订阅者引擎）。
    if !engine.contains("same_thread") {
        problems.push(
            "http_engine::ensure_stream() 里没有「订阅线程 == 当前线程」的判断：\
             换会话后事件收不到，回合不闭合"
                .to_string(),
        );
    }

    // 规则 3：回合事件必须边产生边写出去（否则界面只在结束时一次性收到）。
    let main =
        std::fs::read_to_string(root.join("crates/harnessd/src/main.rs")).unwrap_or_default();
    if !main.contains("on_batch") {
        problems.push(
            "drain_async_events 没有 on_batch 回调：事件会被攒到回合结束才吐出去，\
             界面运行中看不到任何过程"
                .to_string(),
        );
    }

    // 规则 4：起界面时线程体里不许是 auto_approve=false（探针除外）。
    let bad_launchers = sh(
        "grep -rln 'HARNESSD_THREAD_BODY=.*auto_approve.*false' scripts 2>/dev/null \
         | grep -v '^scripts/probe-' || true",
    );
    for f in bad_launchers.lines().filter(|l| !l.trim().is_empty()) {
        problems.push(format!(
            "{f} 用 auto_approve=false 起界面：界面显示不出审批框，回合会卡死（探针请放 scripts/probe-*）"
        ));
    }

    match added_lines(root) {
        Ok(lines) => problems.extend(quality_problems(&lines)),
        Err(error) => problems.push(format!("质量规则无法扫描新增行：{error}")),
    }

    if problems.is_empty() {
        println!("ok lint：8 条事故规则全部满足");
        0
    } else {
        for p in &problems {
            println!("!! {p}");
        }
        println!("FAIL lint：{} 条规则没满足", problems.len());
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(text: &str) -> AddedLine {
        AddedLine {
            path: "src/lib.rs".into(),
            line: 1,
            text: text.into(),
        }
    }

    #[test]
    fn comment_excuses_are_flagged() {
        let problems = quality_problems(&[added("// TODO: temporary workaround")]);
        assert!(problems
            .iter()
            .any(|problem| problem.contains("comment-excuse") || problem.contains("借口")));
    }

    #[test]
    fn domain_temporary_binding_is_not_an_excuse() {
        let problems = quality_problems(&[added("// Dima's temporary MCP binding rewrites names")]);
        assert!(problems.is_empty());
    }

    #[test]
    fn result_default_is_flagged_but_option_default_is_not() {
        let problems = quality_problems(&[added(
            "let text = fs::read_to_string(path).unwrap_or_default();",
        )]);
        assert!(problems.iter().any(|problem| problem.contains("吞掉错误")));
        let problems = quality_problems(&[added("let value = map.get(key).unwrap_or_default();")]);
        assert!(problems.is_empty());
    }

    #[test]
    fn allow_marker_requires_a_reason_and_only_suppresses_its_family() {
        let problems = quality_problems(&[
            added("// write-quality-lint-allow: error-swallow — legacy API has no Result"),
            added("let text = fs::read_to_string(path).unwrap_or_default();"),
            added("// TODO: this family is still active"),
        ]);
        assert!(!problems.iter().any(|problem| problem.contains("吞掉错误")));
        assert!(problems.iter().any(|problem| problem.contains("借口")));
    }

    #[test]
    fn ignored_process_results_are_flagged() {
        let problems = quality_problems(&[added("let _ = child.wait();")]);
        assert!(problems
            .iter()
            .any(|problem| problem.contains("忽略进程结果")));
    }
}
