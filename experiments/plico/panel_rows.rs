//! Partition large fixed columns once. A committed property change invalidates
//! its own chunk. Plico must also invalidate memo ancestors on widget input.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

const CHUNK: usize = 64;
static NEXT_PANEL: AtomicU64 = AtomicU64::new(1);

pub(super) struct RowCache {
    identity: u64,
    owners: Vec<usize>,
    versions: Vec<u64>,
}

impl RowCache {
    pub(super) fn new(nodes: &[Node], bindings: usize) -> Option<Self> {
        let [Node::Group(Group::Column, _, children)] = nodes else {
            return None;
        };
        if !cfg!(feature = "interactive-memo") || children.len() <= CHUNK {
            return None;
        }
        let mut owners = vec![usize::MAX; bindings];
        for (index, chunk) in children.chunks(CHUNK).enumerate() {
            index_bindings(chunk, &mut owners, index);
        }
        assert!(!owners.contains(&usize::MAX));
        Some(Self {
            identity: NEXT_PANEL.fetch_add(1, Ordering::Relaxed),
            owners,
            versions: vec![0; children.len().div_ceil(CHUNK)],
        })
    }

    pub(super) fn invalidate(&mut self, property: usize) {
        let version = &mut self.versions[self.owners[property]];
        *version = version.wrapping_add(1);
    }

    pub(super) fn draw(
        &self,
        ui: &mut Ui<'_>,
        gap: f32,
        rows: &[Node],
        values: &[Property],
        action: &mut Option<(Action, Event)>,
    ) {
        column().key(1i64).gap(gap).width_full().show(ui, |ui| {
            for (index, chunk) in rows.chunks(CHUNK).enumerate() {
                ui.memo((self.identity, index, self.versions[index]), |ui| {
                    // Keys are local to the transparent memo parent.
                    show(ui, chunk, values, action, &mut 0);
                });
            }
        });
    }
}

fn index_bindings(nodes: &[Node], owners: &mut [usize], chunk: usize) {
    for node in nodes {
        match node {
            Node::Group(_, _, children) => index_bindings(children, owners, chunk),
            Node::Label(_, text, style) => {
                owners[*text] = chunk;
                if let Some(i) = style {
                    owners[*i] = chunk;
                }
            }
            Node::Code(a, b, c, d) => {
                for i in [a, b, c, d] {
                    owners[*i] = chunk;
                }
            }
            Node::Toggle(_, i, _) => owners[*i] = chunk,
            Node::Button(..) | Node::Rule => {}
            Node::Child(..) => unreachable!(),
        }
    }
}
