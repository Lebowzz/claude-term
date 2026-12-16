//! Applies Claude Code hook events to a [`Session`]. Pure logic (no UI), so it can be unit-tested.

use serde_json::Value;

use crate::agents::{Agent, AgentState, Session};

pub fn trunc(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s
    }
}

pub fn tool_detail(name: &str, input: &Value) -> Option<String> {
    let get = |k: &str| input[k].as_str().map(|s| s.to_string());
    let v = match name {
        "Bash" | "PowerShell" => get("command"),
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => get("file_path").map(|p| {
            let p = p.replace('\\', "/");
            p.rsplit('/').next().unwrap_or(&p).to_string()
        }),
        "Grep" | "Glob" => get("pattern"),
        "WebFetch" => get("url"),
        "WebSearch" => get("query"),
        "Agent" | "Task" => get("description"),
        _ => None,
    };
    v.map(|s| trunc(&s, 70))
}

pub enum Action {
    OpenFeed(String),
    FeedDone(String),
    Notify(String),
    /// Needs the user right now; the notice disappears once the agent stops waiting.
    Attention(String),
}


/// Apply one hook payload to the session; returns UI side-effects for the caller.
pub fn apply(sess: &mut Session, p: &Value) -> Vec<Action> {
    let ev = p["hook_event_name"].as_str().unwrap_or("");
    let agent_id = p["agent_id"].as_str().map(|s| s.to_string());
    let agent_type = p["agent_type"].as_str().unwrap_or("agent").to_string();
    let mut actions: Vec<Action> = Vec::new();
    if let Some(tp) = p["transcript_path"].as_str().filter(|t| !t.is_empty()) {
        sess.transcript = tp.to_string();
    }
    if let Some(m) = p["model"].as_str().filter(|m| !m.is_empty()) {
        if agent_id.is_none() {
            sess.main.model = Some(m.to_string());
        }
    }

        // The agent this event is about (main thread unless it carries an agent_id).
        // Real sessions also emit events for internal helper agents (no agent_type, never started):
        // only a SubagentStart or a typed agent's tool event creates a subagent card.
        let mut created = false;
        if let Some(aid) = &agent_id {
            let typed = !p["agent_type"].as_str().unwrap_or("").is_empty();
            let creates = ev == "SubagentStart" || (typed && matches!(ev, "PreToolUse" | "PostToolUse" | "PermissionRequest"));
            if sess.sub_mut(aid).is_none() {
                if !creates {
                    return actions;
                }
                sess.subs.push(Agent::new(aid, &agent_type, ""));
                created = true;
            }
        }
        if created {
            actions.push(Action::OpenFeed(agent_id.clone().unwrap()));
        }

        match ev {
            "SessionStart" => sess.main.set_state(AgentState::Idle),
            "UserPromptSubmit" => {
                let prompt = p["prompt"].as_str().unwrap_or("");
                // Synthetic wake-ups (e.g. "<task-notification>…") aren't something the user typed.
                let synthetic = prompt.trim_start().starts_with('<');
                if !synthetic {
                    sess.main.brief = trunc(prompt, 90);
                    // A real new request: forget agents that finished during the previous one.
                    sess.subs.retain(|s| s.state != AgentState::Done);
                }
                sess.main.set_state(AgentState::Working);
                sess.main.tool = None;
                sess.main.last_message = None;
            }
            "PreToolUse" | "PermissionRequest" | "PostToolUse" => {
                let name = p["tool_name"].as_str().unwrap_or("").to_string();
                let detail = tool_detail(&name, &p["tool_input"]);
                if ev == "PreToolUse" && (name == "Agent" || name == "Task") {
                    let st = p["tool_input"]["subagent_type"].as_str().unwrap_or("general-purpose").to_string();
                    let desc = detail.clone().unwrap_or_else(|| trunc(p["tool_input"]["prompt"].as_str().unwrap_or(""), 70));
                    sess.pending_briefs.push_back((st, desc));
                }
                let target = match &agent_id {
                    Some(aid) => sess.sub_mut(aid).unwrap(),
                    None => &mut sess.main,
                };
                match ev {
                    "PreToolUse" => {
                        target.set_state(AgentState::Working);
                        target.tool_count += 1;
                        target.push_log(format!("▶ {name}  {}", detail.clone().unwrap_or_default()));
                        target.tool = Some(name);
                        target.tool_detail = detail;
                    }
                    "PermissionRequest" => {
                        target.set_state(AgentState::Waiting);
                        target.push_log(format!("⚠ needs approval: {name} {}", detail.clone().unwrap_or_default()));
                        target.tool = Some(name.clone());
                        target.tool_detail = detail.clone();
                        let who = if target.kind == "orchestrator" { "Claude".to_string() } else { target.kind.clone() };
                        actions.push(Action::Attention(format!("{who} wants to run {name} {}", detail.unwrap_or_default())));
                    }
                    _ => {
                        // Tool finished (or approved): back to work.
                        target.set_state(AgentState::Working);
                        target.tool = None;
                        target.tool_detail = None;
                    }
                }
            }
            "SubagentStart" => {
                let aid = agent_id.clone().unwrap_or_default();
                let st = agent_type.clone();
                let brief = match sess.pending_briefs.iter().position(|(t, _)| *t == st) {
                    Some(i) => sess.pending_briefs.remove(i).map(|b| b.1),
                    None => sess.pending_briefs.pop_front().map(|b| b.1),
                }
                .unwrap_or_default();
                if let Some(a) = sess.sub_mut(&aid) {
                    a.kind = st;
                    if a.brief.is_empty() {
                        a.brief = brief;
                    }
                    a.set_state(AgentState::Working);
                }
                if !created {
                    actions.push(Action::OpenFeed(aid));
                }
            }
            "SubagentStop" => {
                let aid = agent_id.clone().unwrap_or_default();
                let msg = p["last_assistant_message"].as_str().map(|m| trunc(m, 160));
                if let Some(a) = sess.sub_mut(&aid) {
                    a.set_state(AgentState::Done);
                    a.tool = None;
                    a.tool_detail = None;
                    a.push_log(format!("✔ {}", msg.clone().unwrap_or_else(|| "finished".into())));
                    a.last_message = msg;
                }
                actions.push(Action::FeedDone(aid));
            }
            "Notification" => {
                let nt = p["notification_type"].as_str().unwrap_or("");
                let msg = p["message"].as_str().unwrap_or("").to_string();
                match nt {
                    "idle_prompt" => sess.main.set_state(AgentState::Idle),
                    "permission_prompt" | "agent_needs_input" | "elicitation_dialog" => {
                        let target = match &agent_id {
                            Some(aid) => sess.sub_mut(aid).unwrap(),
                            None => &mut sess.main,
                        };
                        target.set_state(AgentState::Waiting);
                        actions.push(Action::Attention(msg));
                    }
                    _ => actions.push(Action::Notify(msg)),
                }
            }
            "Interrupt" => {
                sess.main.set_state(AgentState::Idle);
                sess.main.tool = None;
                sess.main.tool_detail = None;
            }
            "PermissionDenied" => {
                let target = match &agent_id {
                    Some(aid) => sess.sub_mut(aid).unwrap(),
                    None => &mut sess.main,
                };
                target.set_state(AgentState::Working);
                target.tool = None;
                target.tool_detail = None;
            }
            "Stop" => {
                sess.main.set_state(AgentState::Idle);
                sess.main.tool = None;
                sess.main.tool_detail = None;
                if let Some(m) = p["last_assistant_message"].as_str() {
                    sess.main.last_message = Some(trunc(m, 160));
                }
            }
            _ => {}
        }

    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sess() -> Session {
        Session::new("s", "C:\\proj")
    }

    fn ev(name: &str, extra: Value) -> Value {
        let mut v = json!({ "hook_event_name": name, "session_id": "s" });
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        v
    }

    fn launch_two(s: &mut Session) {
        apply(s, &ev("UserPromptSubmit", json!({"prompt": "do it"})));
        for d in ["count rust files", "count toml files"] {
            apply(s, &ev("PreToolUse", json!({"tool_name":"Agent","tool_input":{"subagent_type":"Explore","description":d}})));
        }
        apply(s, &ev("SubagentStart", json!({"agent_id":"a1","agent_type":"Explore"})));
        apply(s, &ev("SubagentStart", json!({"agent_id":"a2","agent_type":"Explore"})));
    }

    #[test]
    fn briefs_come_from_agent_tool_descriptions_in_order() {
        let mut s = sess();
        launch_two(&mut s);
        assert_eq!(s.subs.len(), 2);
        assert_eq!(s.subs[0].brief, "count rust files");
        assert_eq!(s.subs[1].brief, "count toml files");
        assert!(s.subs.iter().all(|a| a.state == AgentState::Working));
    }

    #[test]
    fn subagent_start_requests_a_feed() {
        let mut s = sess();
        let acts = apply(&mut s, &ev("SubagentStart", json!({"agent_id":"a1","agent_type":"Explore"})));
        assert!(matches!(acts.as_slice(), [Action::OpenFeed(id)] if id == "a1"));
    }

    #[test]
    fn untyped_internal_agent_events_are_ignored() {
        // Real sessions emit SubagentStop for helper agents that never started.
        let mut s = sess();
        launch_two(&mut s);
        let acts = apply(&mut s, &ev("SubagentStop", json!({"agent_id":"zzz"})));
        assert!(acts.is_empty());
        assert_eq!(s.subs.len(), 2);
        let acts = apply(&mut s, &ev("PreToolUse", json!({"agent_id":"zzz","tool_name":"Bash","tool_input":{}})));
        assert!(acts.is_empty());
        assert_eq!(s.subs.len(), 2);
    }

    #[test]
    fn tool_calls_are_attributed_to_the_right_agent() {
        let mut s = sess();
        launch_two(&mut s);
        apply(&mut s, &ev("PreToolUse", json!({"agent_id":"a2","agent_type":"Explore","tool_name":"Bash","tool_input":{"command":"ls -la"}})));
        assert_eq!(s.subs[1].tool_count, 1);
        assert_eq!(s.subs[1].tool_detail.as_deref(), Some("ls -la"));
        assert_eq!(s.subs[0].tool_count, 0);
        assert_eq!(s.main.tool_count, 2); // the two Agent calls
        apply(&mut s, &ev("PostToolUse", json!({"agent_id":"a2","agent_type":"Explore","tool_name":"Bash","tool_input":{}})));
        assert!(s.subs[1].tool.is_none());
    }

    #[test]
    fn main_stop_does_not_finish_background_agents() {
        let mut s = sess();
        launch_two(&mut s);
        apply(&mut s, &ev("Stop", json!({})));
        assert_eq!(s.main.state, AgentState::Idle);
        assert_eq!(s.active_subs(), 2);
        apply(&mut s, &ev("SubagentStop", json!({"agent_id":"a1","agent_type":"Explore","last_assistant_message":"10 files"})));
        assert_eq!(s.active_subs(), 1);
        assert_eq!(s.subs[0].state, AgentState::Done);
        assert_eq!(s.subs[0].last_message.as_deref(), Some("10 files"));
    }

    #[test]
    fn synthetic_wakeup_prompts_keep_finished_agents_but_real_prompts_clear_them() {
        let mut s = sess();
        launch_two(&mut s);
        apply(&mut s, &ev("SubagentStop", json!({"agent_id":"a1","agent_type":"Explore"})));
        apply(&mut s, &ev("UserPromptSubmit", json!({"prompt":"<task-notification>agent finished</task-notification>"})));
        assert_eq!(s.subs.len(), 2, "finished agents must survive synthetic wake-ups");
        assert_eq!(s.main.brief, "do it", "brief must not be replaced by synthetic text");
        apply(&mut s, &ev("UserPromptSubmit", json!({"prompt":"next question"})));
        assert_eq!(s.subs.len(), 1, "a real prompt forgets finished agents");
        assert_eq!(s.main.brief, "next question");
    }

    #[test]
    fn permission_request_waits_then_work_resumes() {
        let mut s = sess();
        launch_two(&mut s);
        let acts = apply(&mut s, &ev("PermissionRequest", json!({"agent_id":"a1","agent_type":"Explore","tool_name":"Bash","tool_input":{"command":"rm -rf x"}})));
        assert_eq!(s.subs[0].state, AgentState::Waiting);
        assert!(acts.iter().any(|a| matches!(a, Action::Attention(t) if t.contains("rm -rf x") && t.starts_with("Explore"))));
        apply(&mut s, &ev("PostToolUse", json!({"agent_id":"a1","agent_type":"Explore","tool_name":"Bash","tool_input":{}})));
        assert_eq!(s.subs[0].state, AgentState::Working);
    }

    #[test]
    fn notifications_set_idle_or_waiting() {
        let mut s = sess();
        apply(&mut s, &ev("UserPromptSubmit", json!({"prompt":"x"})));
        apply(&mut s, &ev("Notification", json!({"notification_type":"permission_prompt","message":"Claude needs your permission"})));
        assert_eq!(s.main.state, AgentState::Waiting);
        apply(&mut s, &ev("Notification", json!({"notification_type":"idle_prompt","message":"waiting"})));
        assert_eq!(s.main.state, AgentState::Idle);
    }

    #[test]
    fn tool_detail_shortens_paths_and_text() {
        assert_eq!(tool_detail("Read", &json!({"file_path":"C:\\a\\b\\c.rs"})).as_deref(), Some("c.rs"));
        let long = "x".repeat(200);
        let d = tool_detail("Bash", &json!({"command": long})).unwrap();
        assert!(d.chars().count() <= 71 && d.ends_with('…'));
        assert!(tool_detail("Unknown", &json!({})).is_none());
    }
}
