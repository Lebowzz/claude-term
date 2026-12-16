//! Data model for Claude sessions and their subagents, fed by hook events.

use std::collections::VecDeque;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentState {
    Idle,
    Working,
    /// Blocked on the user (permission prompt etc.).
    Waiting,
    /// Subagent finished.
    Done,
}

#[derive(Clone)]
pub struct Agent {
    /// Hook agent id; "main" for the orchestrator.
    pub id: String,
    pub kind: String,
    /// Short human description ("Explore the auth module").
    pub brief: String,
    pub state: AgentState,
    pub tool: Option<String>,
    pub tool_detail: Option<String>,
    pub tool_count: u32,
    pub since: Instant,
    pub started: Instant,
    pub log: VecDeque<String>,
    pub last_message: Option<String>,
}

impl Agent {
    pub fn new(id: &str, kind: &str, brief: &str) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            brief: brief.into(),
            state: AgentState::Idle,
            tool: None,
            tool_detail: None,
            tool_count: 0,
            since: Instant::now(),
            started: Instant::now(),
            log: VecDeque::new(),
            last_message: None,
        }
    }

    pub fn set_state(&mut self, s: AgentState) {
        if self.state != s {
            self.state = s;
            self.since = Instant::now();
        }
    }

    pub fn push_log(&mut self, line: String) {
        self.log.push_back(line);
        while self.log.len() > 200 {
            self.log.pop_front();
        }
    }
}

pub struct Session {
    pub session_id: String,
    pub main: Agent,
    pub subs: Vec<Agent>,
    /// Briefs queued from Task/Agent tool calls, waiting to be matched to a SubagentStart.
    pub pending_briefs: VecDeque<(String, String)>,
    pub cwd: String,
    /// Consecutive screen checks that disagreed with a Waiting state / a Working state.
    pub waiting_mismatch: u8,
    pub working_mismatch: u8,
}

impl Session {
    pub fn new(session_id: &str, cwd: &str) -> Self {
        Self {
            session_id: session_id.into(),
            main: Agent::new("main", "orchestrator", ""),
            subs: Vec::new(),
            pending_briefs: VecDeque::new(),
            cwd: cwd.into(),
            waiting_mismatch: 0,
            working_mismatch: 0,
        }
    }

    pub fn active_subs(&self) -> usize {
        self.subs.iter().filter(|s| s.state != AgentState::Done).count()
    }

    pub fn sub_mut(&mut self, id: &str) -> Option<&mut Agent> {
        self.subs.iter_mut().find(|s| s.id == id)
    }

    /// Cross-check hook-derived state against the screen heuristic (`screen`), which Claude Code
    /// has no hook for in some cases (e.g. rejecting a permission prompt with Esc, or interrupting).
    /// Call every ~300ms. Returns true if something was corrected.
    pub fn reconcile(&mut self, screen: Option<crate::claude::ClaudeState>) -> bool {
        use crate::claude::ClaudeState as C;
        let Some(screen) = screen else { return false };
        let mut changed = false;

        let any_waiting = self.main.state == AgentState::Waiting || self.subs.iter().any(|a| a.state == AgentState::Waiting);
        if any_waiting && screen != C::Waiting {
            self.waiting_mismatch = self.waiting_mismatch.saturating_add(1);
        } else {
            self.waiting_mismatch = 0;
        }
        if self.waiting_mismatch >= 3 {
            let next = if screen == C::Working { AgentState::Working } else { AgentState::Idle };
            if self.main.state == AgentState::Waiting {
                self.main.set_state(next);
                self.main.tool = None;
                self.main.tool_detail = None;
            }
            for a in self.subs.iter_mut().filter(|a| a.state == AgentState::Waiting) {
                a.set_state(AgentState::Working);
            }
            self.waiting_mismatch = 0;
            changed = true;
        }

        // Hooks say the orchestrator is working, but the screen has shown an idle prompt for a while
        // (e.g. interrupted with Esc) and no subagents are running.
        if self.main.state == AgentState::Working && self.active_subs() == 0 && screen == C::Idle {
            self.working_mismatch = self.working_mismatch.saturating_add(1);
        } else {
            self.working_mismatch = 0;
        }
        if self.working_mismatch >= 13 {
            self.main.set_state(AgentState::Idle);
            self.main.tool = None;
            self.main.tool_detail = None;
            self.working_mismatch = 0;
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::ClaudeState as C;

    #[test]
    fn stale_waiting_clears_after_prompt_disappears() {
        let mut s = Session::new("s", "C:\\p");
        s.main.set_state(AgentState::Waiting);
        // Prompt still on screen: stays waiting.
        for _ in 0..10 {
            assert!(!s.reconcile(Some(C::Waiting)));
        }
        assert_eq!(s.main.state, AgentState::Waiting);
        // Prompt gone (user pressed Esc): clears after a few checks, not instantly.
        assert!(!s.reconcile(Some(C::Idle)));
        assert!(!s.reconcile(Some(C::Idle)));
        assert!(s.reconcile(Some(C::Idle)));
        assert_eq!(s.main.state, AgentState::Idle);
    }

    #[test]
    fn waiting_resumes_work_if_screen_shows_activity() {
        let mut s = Session::new("s", "C:\\p");
        s.main.set_state(AgentState::Waiting);
        for _ in 0..3 {
            s.reconcile(Some(C::Working));
        }
        assert_eq!(s.main.state, AgentState::Working);
    }

    #[test]
    fn interrupted_work_goes_idle_but_busy_subagents_keep_it_working() {
        let mut s = Session::new("s", "C:\\p");
        s.main.set_state(AgentState::Working);
        for _ in 0..12 {
            s.reconcile(Some(C::Idle));
        }
        assert_eq!(s.main.state, AgentState::Working, "needs a sustained mismatch");
        s.reconcile(Some(C::Idle));
        assert_eq!(s.main.state, AgentState::Idle);

        let mut s = Session::new("s", "C:\\p");
        s.main.set_state(AgentState::Working);
        s.subs.push(Agent::new("a", "Explore", "x"));
        s.subs[0].set_state(AgentState::Working);
        for _ in 0..40 {
            s.reconcile(Some(C::Idle));
        }
        assert_eq!(s.main.state, AgentState::Working);
    }

    #[test]
    fn no_screen_info_changes_nothing() {
        let mut s = Session::new("s", "C:\\p");
        s.main.set_state(AgentState::Waiting);
        for _ in 0..20 {
            assert!(!s.reconcile(None));
        }
        assert_eq!(s.main.state, AgentState::Waiting);
    }
}
