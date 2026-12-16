//! Git history for the project the focused Claude session works in, drawn as a lane graph.
//!
//! A background thread polls `git` (never blocking the UI, never opening a console window) and the UI paints
//! the result. The lane layout is pure code (`layout`) and unit-tested.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub age: String,
    pub refs: Vec<String>,
    pub subject: String,
}

#[derive(Clone, Debug, Default)]
pub struct GitState {
    /// The directory this state was fetched for.
    pub dir: String,
    /// Repository root; `None` when the directory is not inside a git repository.
    pub root: Option<String>,
    pub branch: String,
    pub dirty: usize,
    pub commits: Vec<Commit>,
    pub rows: Vec<GraphRow>,
}

/// Geometry of one commit row. Lanes ("slots") keep a stable column for as long as they live.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphRow {
    pub node: usize,
    /// The commit was expected by a lane above it (false for a branch tip).
    pub has_top: bool,
    /// Lanes that simply pass through this row.
    pub pass: Vec<usize>,
    /// Lanes the commit's parents continue in (edges drawn from the node downwards).
    pub parents: Vec<usize>,
}

pub fn layout(commits: &[Commit]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    for c in commits {
        let matching: Vec<usize> =
            lanes.iter().enumerate().filter(|(_, l)| l.as_deref() == Some(c.hash.as_str())).map(|(i, _)| i).collect();
        let node = match matching.first() {
            Some(&i) => i,
            None => match lanes.iter().position(|l| l.is_none()) {
                Some(i) => i,
                None => {
                    lanes.push(None);
                    lanes.len() - 1
                }
            },
        };
        let pass: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(i, l)| l.is_some() && !matching.contains(i))
            .map(|(i, _)| i)
            .collect();
        for &i in &matching {
            lanes[i] = None;
        }
        let mut parents = Vec::new();
        for (k, p) in c.parents.iter().enumerate() {
            let slot = if let Some(j) = lanes.iter().position(|l| l.as_deref() == Some(p.as_str())) {
                j
            } else if k == 0 {
                lanes[node] = Some(p.clone());
                node
            } else if let Some(j) = lanes.iter().position(|l| l.is_none()) {
                lanes[j] = Some(p.clone());
                j
            } else {
                lanes.push(Some(p.clone()));
                lanes.len() - 1
            };
            parents.push(slot);
        }
        while lanes.last().is_some_and(|l| l.is_none()) {
            lanes.pop();
        }
        rows.push(GraphRow { node, has_top: !matching.is_empty(), pass, parents });
    }
    rows
}

fn git(dir: &str, args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn fetch(dir: &str) -> GitState {
    let Some(root) = git(dir, &["rev-parse", "--show-toplevel"]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return GitState::default();
    };
    let branch = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).map(|s| s.trim().to_string()).unwrap_or_default();
    let dirty = git(dir, &["status", "--porcelain"]).map(|s| s.lines().count()).unwrap_or(0);
    let log = git(
        dir,
        &["log", "--all", "--date-order", "-n", "150", "--pretty=format:%H%x1f%P%x1f%an%x1f%ar%x1f%D%x1f%s"],
    )
    .unwrap_or_default();
    let commits: Vec<Commit> = log
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\u{1f}').collect();
            (f.len() >= 6).then(|| Commit {
                hash: f[0].to_string(),
                parents: f[1].split_whitespace().map(String::from).collect(),
                author: f[2].to_string(),
                age: f[3].to_string(),
                refs: f[4].split(", ").filter(|s| !s.is_empty()).map(String::from).collect(),
                subject: f[5].to_string(),
            })
        })
        .collect();
    let rows = layout(&commits);
    GitState { dir: String::new(), root: Some(root), branch, dirty, commits, rows }
}

/// Polls git for whichever directory the UI last asked about, while the UI says the panel is visible.
pub struct Watcher {
    dir: Arc<Mutex<String>>,
    pub visible: Arc<AtomicBool>,
    rx: Receiver<GitState>,
    pub state: GitState,
}

impl Watcher {
    pub fn start(ctx: egui::Context) -> Self {
        let dir = Arc::new(Mutex::new(String::new()));
        let visible = Arc::new(AtomicBool::new(true));
        let (tx, rx) = mpsc::channel();
        {
            let (dir, visible) = (dir.clone(), visible.clone());
            std::thread::spawn(move || {
                let mut last_dir = String::new();
                loop {
                    let d = dir.lock().unwrap().clone();
                    if !d.is_empty() && visible.load(Ordering::Relaxed) {
                        let mut st = fetch(&d);
                        st.dir = d.clone();
                        let _ = tx.send(st);
                        ctx.request_repaint();
                    }
                    // poll quickly right after the directory changes, then every few seconds
                    let wait = if d != last_dir { 300 } else { 3000 };
                    last_dir = d;
                    std::thread::sleep(Duration::from_millis(wait));
                }
            });
        }
        Self { dir, visible, rx, state: GitState::default() }
    }

    pub fn set_dir(&self, d: &str) {
        let mut cur = self.dir.lock().unwrap();
        if *cur != d {
            *cur = d.to_string();
        }
    }

    /// Pull in the newest result, if any.
    pub fn update(&mut self) {
        while let Ok(s) = self.rx.try_recv() {
            self.state = s;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(h: &str, parents: &[&str]) -> Commit {
        Commit { hash: h.into(), parents: parents.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn linear_history_stays_in_one_lane() {
        let rows = layout(&[c("c", &["b"]), c("b", &["a"]), c("a", &[])]);
        assert!(rows.iter().all(|r| r.node == 0 && r.pass.is_empty()));
        assert_eq!(rows[0].parents, vec![0]);
        assert!(!rows[0].has_top && rows[1].has_top && rows[2].has_top);
        assert!(rows[2].parents.is_empty());
    }

    #[test]
    fn merge_opens_a_second_lane_and_the_branch_rejoins() {
        // m merges (p1=a-side, p2=b-side); both descend from base
        let rows = layout(&[c("m", &["a", "b"]), c("a", &["base"]), c("b", &["base"]), c("base", &[])]);
        assert_eq!(rows[0].parents, vec![0, 1]); // second parent opens lane 1
        assert_eq!(rows[1].node, 0);
        assert_eq!(rows[1].pass, vec![1]); // lane 1 passes through `a`
        assert_eq!(rows[2].node, 1); // b sits in lane 1
        assert_eq!(rows[2].pass, vec![0]);
        assert_eq!(rows[2].parents, vec![0]); // b rejoins lane 0, where base is expected
        assert_eq!(rows[3].node, 0);
        assert!(rows[3].pass.is_empty());
    }

    #[test]
    fn parallel_branch_tips_get_separate_lanes() {
        let rows = layout(&[c("x", &["base"]), c("y", &["base"]), c("base", &[])]);
        assert_eq!(rows[0].node, 0);
        assert_eq!(rows[1].node, 1);
        assert_eq!(rows[1].pass, vec![0]);
        assert_eq!(rows[1].parents, vec![0]); // y joins x's lane, which expects base
        assert_eq!(rows[2].node, 0);
    }

    #[test]
    fn fetch_outside_a_repo_is_empty() {
        let d = std::env::temp_dir().join("ct-not-a-repo-test");
        let _ = std::fs::create_dir_all(&d);
        assert!(fetch(d.to_str().unwrap()).root.is_none());
    }
}
