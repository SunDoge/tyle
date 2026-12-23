// Included in the temporary copy of content.rs. Only the fixed health template
// is supported. Bindings 0..rows address buttons, rows addresses the summary.
impl Content {
    fn label_at(&mut self, binding: usize, rows: usize) -> Result<&mut String, tyle::Trap> {
        let node = self
            .tree
            .nodes
            .get_mut(3 + binding)
            .ok_or(tyle::Trap::Bounds)?;
        let Declaration::Builtin(spec, false, None) = &mut node.declaration else {
            return Err(tyle::Trap::SignatureMismatch);
        };
        match &mut spec.kind {
            UiKind::Button { label, .. } if binding < rows => Ok(label),
            UiKind::Text { content } if binding == rows => Ok(content),
            _ => Err(tyle::Trap::SignatureMismatch),
        }
    }
    pub(crate) fn apply_labels(
        &mut self,
        rows: usize,
        heap: &tyle::Heap<'_>,
        batch: &tyle::vm::HostBatch,
    ) -> Result<usize, tyle::Trap> {
        // Reject the complete batch before mutation on invalid shape, order or payload.
        let mut last = None;
        for cmd in batch.iter() {
            let [tyle::Value::I64(index), label] = cmd.args else {
                return Err(tyle::Trap::SignatureMismatch);
            };
            if cmd.tag != 1
                || *index < 0
                || *index > rows as i64
                || last.is_some_and(|i| i >= *index)
                || heap.as_str(*label)?.len() > 128
            {
                return Err(tyle::Trap::Bounds);
            }
            last = Some(*index);
            self.label_at(*index as usize, rows)?;
        }
        let mut changed = 0;
        for cmd in batch.iter() {
            let [tyle::Value::I64(index), label] = cmd.args else {
                unreachable!()
            };
            let target = self.label_at(*index as usize, rows)?;
            let text = heap.as_str(*label)?;
            if target != text {
                target.clear();
                target.push_str(text);
                changed += 1;
            }
        }
        Ok(changed)
    }
    pub(crate) fn caption_bytes(&mut self, rows: usize) -> usize {
        (0..=rows)
            .map(|i| self.label_at(i, rows).unwrap().len())
            .sum()
    }
    pub(crate) fn check_labels(&mut self, rows: usize, selected: i64, refreshed: i64) {
        assert_eq!(self.tree.nodes.len(), rows + 4);
        for i in 0..rows {
            let value = if i == 0 { refreshed } else { i as i64 };
            assert_eq!(
                self.label_at(i, rows).unwrap(),
                &format!("Category {i}: {value}")
            );
        }
        assert_eq!(
            self.label_at(rows, rows).unwrap(),
            &format!("Selected {selected}")
        );
    }
}
