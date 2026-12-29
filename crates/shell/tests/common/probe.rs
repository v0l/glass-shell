use glass_bench::core::input::Point;
use glass_bench::ui::look::Surface;
use glass_bench::widgets::Id;
use glass_bench::widgets::tree::{Kind, Node};

fn target(n: &Node) -> bool {
    n.focusable() || n.surface == Some(Surface::Row)
}

fn within(nodes: &[Node], at: usize, outer: usize) -> bool {
    let mut up = nodes[at].parent as usize;
    while up < nodes.len() && up != outer {
        up = nodes[up].parent as usize;
    }
    up == outer
}

fn clipped(nodes: &[Node], at: usize, x: f32, y: f32) -> bool {
    let mut up = nodes[at].parent as usize;
    while up < nodes.len() {
        let n = &nodes[up];
        if matches!(n.kind, Kind::Scroll | Kind::VList) && !n.rect.contains(x, y) {
            return true;
        }
        up = n.parent as usize;
    }
    false
}

pub fn probes(nodes: &[Node]) -> Vec<(Id, Point)> {
    let mut found = Vec::new();
    for (i, row) in nodes.iter().enumerate().filter(|(_, n)| target(n)) {
        let inside: Vec<usize> = (0..nodes.len())
            .filter(|&at| within(nodes, at, i))
            .collect();
        let r = row.rect;
        let edges = [(r.x + 1.0, r.y + r.h / 2.0), (r.right() - 1.0, r.y + 1.0)];
        let centres = inside
            .iter()
            .map(|&at| nodes[at].rect)
            .filter(|c| c.w > 0.0 && c.h > 0.0)
            .map(|c| c.center());
        for (x, y) in edges.into_iter().chain(centres) {
            let taken = inside
                .iter()
                .any(|&at| target(&nodes[at]) && nodes[at].rect.contains(x, y));
            if !taken && !clipped(nodes, i, x, y) {
                found.push((row.id, Point { x, y }));
            }
        }
    }
    found
}
