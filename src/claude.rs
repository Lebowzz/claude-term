//! Heuristic detection of Claude Code session state from what's on screen.
//!
//! This is the "phase 1" detector. Phase 3 replaces/augments it with Claude Code hooks
//! and transcript (`~/.claude/projects/*.jsonl`) ingestion for exact data.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClaudeState {
    /// Not a Claude session.
    None,
    Idle,
    Working,
    /// Blocked on a permission prompt / question.
    Waiting,
}

impl ClaudeState {
    pub fn label(self) -> &'static str {
        match self {
            ClaudeState::None => "shell",
            ClaudeState::Idle => "idle",
            ClaudeState::Working => "working",
            ClaudeState::Waiting => "needs you",
        }
    }
}

#[derive(Default, Clone)]
pub struct Detected {
    pub state: Option<ClaudeState>,
    /// Number of subagent ("Task") lines that look active on screen.
    pub subagents: usize,
    /// Last "● Tool(...)" style line, i.e. what Claude is doing right now.
    pub activity: Option<String>,
}

pub fn detect(title: &str, lines: &[String], launched_claude: bool) -> Detected {
    let text = lines.join("\n");
    let title_l = title.to_lowercase();
    let looks_claude = launched_claude
        || title_l.contains("claude")
        || text.contains("Claude Code")
        || text.contains("? for shortcuts")
        || text.contains("esc to interrupt");
    if !looks_claude {
        return Detected::default();
    }

    let waiting = text.contains("Do you want to")
        || text.contains("❯ 1. Yes")
        || text.contains("1. Yes")
        || text.contains("Esc to cancel")
        || text.contains("(y/n)");
    let working = text.contains("esc to interrupt") || text.contains("ctrl+c to interrupt");

    let state = if waiting {
        ClaudeState::Waiting
    } else if working {
        ClaudeState::Working
    } else {
        ClaudeState::Idle
    };

    let mut subagents = 0;
    let mut activity = None;
    for l in lines {
        let t = l.trim_start();
        if let Some(rest) = t.strip_prefix('●').or_else(|| t.strip_prefix('⏺')) {
            let rest = rest.trim();
            if rest.starts_with("Task(") || rest.starts_with("Agent(") {
                subagents += 1;
            }
            if rest.contains('(') {
                activity = Some(rest.chars().take(80).collect());
            }
        }
    }
    Detected { state: Some(state), subagents, activity }
}
