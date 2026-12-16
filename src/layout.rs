//! Split-pane layout tree (tmux style).

use egui::{Rect, Sense, Ui, pos2, vec2};

pub type PaneId = u64;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Dir {
    /// Panes side by side.
    Horizontal,
    /// Panes stacked.
    Vertical,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub enum Node {
    Leaf(PaneId),
    Split { dir: Dir, ratio: f32, a: Box<Node>, b: Box<Node> },
    /// Panes stacked top to bottom with equal heights (side feeds / run panes).
    Stack(Vec<PaneId>),
    /// Panes side by side with equal widths (subagent feeds under their parent pane).
    Row(Vec<PaneId>),
}

impl Node {
    /// Rename every pane id (used when a layout is rebuilt with new panes).
    pub fn map_ids(&mut self, f: &dyn Fn(PaneId) -> PaneId) {
        match self {
            Node::Leaf(id) => *id = f(*id),
            Node::Split { a, b, .. } => {
                a.map_ids(f);
                b.map_ids(f);
            }
            Node::Stack(v) | Node::Row(v) => v.iter_mut().for_each(|i| *i = f(*i)),
        }
    }

    pub fn leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Stack(v) | Node::Row(v) => out.extend(v.iter().copied()),
            Node::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    pub fn contains(&self, id: PaneId) -> bool {
        let mut v = Vec::new();
        self.leaves(&mut v);
        v.contains(&id)
    }

    /// Replace leaf `target` by a split containing it and `new_id`.
    pub fn split(&mut self, target: PaneId, new_id: PaneId, dir: Dir, ratio: f32) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split {
                    dir,
                    ratio,
                    a: Box::new(Node::Leaf(target)),
                    b: Box::new(Node::Leaf(new_id)),
                };
                true
            }
            Node::Leaf(_) | Node::Stack(_) | Node::Row(_) => false,
            Node::Split { a, b, .. } => a.split(target, new_id, dir, ratio) || b.split(target, new_id, dir, ratio),
        }
    }

    /// Replace leaf `target` by [target | Stack([new_id])] (stack on the right).
    pub fn split_stack(&mut self, target: PaneId, new_id: PaneId, ratio: f32) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split { dir: Dir::Horizontal, ratio, a: Box::new(Node::Leaf(target)), b: Box::new(Node::Stack(vec![new_id])) };
                true
            }
            Node::Leaf(_) | Node::Stack(_) | Node::Row(_) => false,
            Node::Split { a, b, .. } => a.split_stack(target, new_id, ratio) || b.split_stack(target, new_id, ratio),
        }
    }

    /// Replace leaf `target` by [target over Row([new_id])] (a strip of equal-width panes underneath).
    pub fn split_row(&mut self, target: PaneId, new_id: PaneId, ratio: f32) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split { dir: Dir::Vertical, ratio, a: Box::new(Node::Leaf(target)), b: Box::new(Node::Row(vec![new_id])) };
                true
            }
            Node::Leaf(_) | Node::Stack(_) | Node::Row(_) => false,
            Node::Split { a, b, .. } => a.split_row(target, new_id, ratio) || b.split_row(target, new_id, ratio),
        }
    }

    /// Append `new_id` to the stack or row that contains `anchor`.
    pub fn stack_push(&mut self, anchor: PaneId, new_id: PaneId) -> bool {
        match self {
            Node::Stack(v) | Node::Row(v) if v.contains(&anchor) => {
                v.push(new_id);
                true
            }
            Node::Leaf(_) | Node::Stack(_) | Node::Row(_) => false,
            Node::Split { a, b, .. } => a.stack_push(anchor, new_id) || b.stack_push(anchor, new_id),
        }
    }

    /// Remove a leaf; returns the remaining tree (None if it was the last one).
    pub fn remove(self, id: PaneId) -> Option<Node> {
        match self {
            Node::Leaf(x) => (x != id).then_some(Node::Leaf(x)),
            Node::Stack(mut v) => {
                v.retain(|x| *x != id);
                (!v.is_empty()).then_some(Node::Stack(v))
            }
            Node::Row(mut v) => {
                v.retain(|x| *x != id);
                (!v.is_empty()).then_some(Node::Row(v))
            }
            Node::Split { dir, ratio, a, b } => match (a.remove(id), b.remove(id)) {
                (None, None) => None,
                (Some(n), None) | (None, Some(n)) => Some(n),
                (Some(a), Some(b)) => Some(Node::Split { dir, ratio, a: Box::new(a), b: Box::new(b) }),
            },
        }
    }
}

const GAP: f32 = 4.0;

/// Compute pane rectangles, handling divider dragging along the way.
pub fn layout(ui: &mut Ui, node: &mut Node, rect: Rect, path: u64, out: &mut Vec<(PaneId, Rect)>) {
    match node {
        Node::Leaf(id) => out.push((*id, rect)),
        Node::Stack(v) => {
            let n = v.len().max(1) as f32;
            let h = rect.height() / n;
            for (i, id) in v.iter().enumerate() {
                let top = rect.top() + h * i as f32;
                let gap = if i + 1 < v.len() { GAP } else { 0.0 };
                out.push((*id, Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), top + h - gap))));
            }
        }
        Node::Row(v) => {
            let n = v.len().max(1) as f32;
            let w = rect.width() / n;
            for (i, id) in v.iter().enumerate() {
                let left = rect.left() + w * i as f32;
                let gap = if i + 1 < v.len() { GAP } else { 0.0 };
                out.push((*id, Rect::from_min_max(pos2(left, rect.top()), pos2(left + w - gap, rect.bottom()))));
            }
        }
        Node::Split { dir, ratio, a, b } => {
            let (ra, rb, bar) = match dir {
                Dir::Horizontal => {
                    let x = rect.left() + rect.width() * *ratio;
                    (
                        Rect::from_min_max(rect.min, pos2(x - GAP / 2.0, rect.bottom())),
                        Rect::from_min_max(pos2(x + GAP / 2.0, rect.top()), rect.max),
                        Rect::from_min_max(pos2(x - GAP / 2.0, rect.top()), pos2(x + GAP / 2.0, rect.bottom())),
                    )
                }
                Dir::Vertical => {
                    let y = rect.top() + rect.height() * *ratio;
                    (
                        Rect::from_min_max(rect.min, pos2(rect.right(), y - GAP / 2.0)),
                        Rect::from_min_max(pos2(rect.left(), y + GAP / 2.0), rect.max),
                        Rect::from_min_max(pos2(rect.left(), y - GAP / 2.0), pos2(rect.right(), y + GAP / 2.0)),
                    )
                }
            };
            let grab = bar.expand2(match dir {
                Dir::Horizontal => vec2(3.0, 0.0),
                Dir::Vertical => vec2(0.0, 3.0),
            });
            let resp = ui.interact(grab, egui::Id::new(("split", path)), Sense::drag());
            if resp.hovered() || resp.dragged() {
                ui.set_cursor_icon(match dir {
                    Dir::Horizontal => egui::CursorIcon::ResizeHorizontal,
                    Dir::Vertical => egui::CursorIcon::ResizeVertical,
                });
            }
            if resp.dragged() {
                if let Some(p) = resp.interact_pointer_pos() {
                    *ratio = match dir {
                        Dir::Horizontal => (p.x - rect.left()) / rect.width(),
                        Dir::Vertical => (p.y - rect.top()) / rect.height(),
                    }
                    .clamp(0.1, 0.9);
                }
            }
            let col = if resp.hovered() || resp.dragged() {
                egui::Color32::from_rgb(110, 130, 200)
            } else {
                egui::Color32::from_gray(50)
            };
            ui.painter().rect_filled(bar, 0.0, col);
            layout(ui, a, ra, path * 2 + 1, out);
            layout(ui, b, rb, path * 2 + 2, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaves(n: &Node) -> Vec<PaneId> {
        let mut v = Vec::new();
        n.leaves(&mut v);
        v
    }

    #[test]
    fn split_adds_pane_next_to_target() {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, 2, Dir::Horizontal, 0.5));
        assert!(n.split(2, 3, Dir::Vertical, 0.5));
        assert_eq!(leaves(&n), vec![1, 2, 3]);
    }

    #[test]
    fn split_of_missing_target_changes_nothing() {
        let mut n = Node::Leaf(1);
        assert!(!n.split(9, 2, Dir::Horizontal, 0.5));
        assert_eq!(leaves(&n), vec![1]);
    }

    #[test]
    fn remove_collapses_splits() {
        let mut n = Node::Leaf(1);
        n.split(1, 2, Dir::Horizontal, 0.5);
        n.split(2, 3, Dir::Vertical, 0.5);
        let n = n.remove(2).unwrap();
        assert_eq!(leaves(&n), vec![1, 3]);
        let n = n.remove(1).unwrap();
        assert!(matches!(n, Node::Leaf(3)));
        assert!(n.remove(3).is_none());
    }

    #[test]
    fn row_sits_under_target_and_grows() {
        let mut n = Node::Leaf(1);
        assert!(n.split_row(1, 2, 0.6));
        assert!(n.stack_push(2, 3));
        assert_eq!(leaves(&n), vec![1, 2, 3]);
        assert!(matches!(&n, Node::Split { dir: Dir::Vertical, b, .. } if matches!(**b, Node::Row(_))));
        let n = n.remove(2).unwrap();
        assert_eq!(leaves(&n), vec![1, 3]);
    }

    #[test]
    fn stack_grows_and_shrinks() {
        let mut n = Node::Leaf(1);
        assert!(n.split_stack(1, 2, 0.6));
        assert!(n.stack_push(2, 3));
        assert!(n.stack_push(3, 4));
        assert_eq!(leaves(&n), vec![1, 2, 3, 4]);
        // Pushing onto a pane that isn't in a stack fails.
        assert!(!n.stack_push(1, 5));
        let n = n.remove(3).unwrap();
        assert_eq!(leaves(&n), vec![1, 2, 4]);
        // Removing the last stacked panes collapses the stack and the split.
        let n = n.remove(2).unwrap().remove(4).unwrap();
        assert!(matches!(n, Node::Leaf(1)));
    }

    #[test]
    fn contains_finds_stacked_panes() {
        let mut n = Node::Leaf(1);
        n.split_stack(1, 2, 0.6);
        assert!(n.contains(2));
        assert!(!n.contains(7));
    }
}
