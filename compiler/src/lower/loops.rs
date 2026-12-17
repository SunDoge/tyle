use super::*;

#[derive(Default, Clone, Copy)]
pub(super) enum LoopMode {
    #[default]
    Control, // while and for
    Statement,
    Value(Option<Annotation>),
}

pub(super) struct Exit {
    pub jump: usize,
    value: Option<Reg>,
}

#[derive(Default)]
pub(super) struct LoopEdges<'a> {
    label: Option<&'a str>,
    mode: LoopMode,
    pub cleanup_base: usize,
    pub breaks: Vec<Exit>,
    pub continues: Vec<usize>,
}

impl<'a> Builder<'a> {
    pub(super) fn enter_loop(&mut self, label: Option<Token<'a>>, mode: LoopMode) -> Result<()> {
        if let Some(name) = label
            && self.loops.iter().any(|e| e.label == Some(name.text))
        {
            return Err(diag("E227", "duplicate active loop label", name.span));
        }
        self.loops.push(LoopEdges {
            cleanup_base: self.defers.len(),
            mode,
            label: label.map(|t| t.text),
            ..LoopEdges::default()
        });
        Ok(())
    }

    pub(super) fn loop_index(&self, target: Option<Token>, s: Span) -> Result<usize> {
        if let Some(name) = target {
            self.loops
                .iter()
                .rposition(|e| e.label == Some(name.text))
                .ok_or_else(|| diag("E227", "unknown loop label", name.span))
        } else {
            self.loops
                .len()
                .checked_sub(1)
                .ok_or_else(|| diag("E227", "break or continue outside a loop", s))
        }
    }

    pub(super) fn break_loop(
        &mut self,
        target: Option<Token>,
        value: Option<&Expr<'a>>,
        s: Span,
    ) -> Result<()> {
        let i = self.loop_index(target, s)?;
        let value = if let Some(expr) = value {
            let hint = match self.loops[i].mode {
                LoopMode::Control => {
                    return Err(diag("E227", "only loop accepts a break value", s));
                }
                LoopMode::Statement => {
                    return Err(diag(
                        "E232",
                        "use let _ = loop {...}; to discard a result",
                        s,
                    ));
                }
                LoopMode::Value(hint) => hint,
            };
            let src = self.contextual(expr, hint)?;
            self.cleanup_since(self.loops[i].cleanup_base, s);
            // Reserve a move at this exit. Resolve its destination after
            // unreachable jumps have been removed from the enclosing blocks.
            self.emit(Op::Move(src, src), expr.span);
            Some(src)
        } else {
            self.cleanup_since(self.loops[i].cleanup_base, s);
            None
        };
        let jump = self.emit(Op::Jump(0), s);
        self.loops[i].breaks.push(Exit { jump, value });
        Ok(())
    }

    pub(super) fn lower_loop(
        &mut self,
        label: Option<Token<'a>>,
        condition: Option<&Expr<'a>>,
        body: &[Stmt<'a>],
        mode: LoopMode,
        s: Span,
    ) -> Result<LoopEdges<'a>> {
        let start = self.code.len();
        let exit = if let Some(cond) = condition {
            let c = self.check(cond, Type::Bool)?;
            Some(self.emit(Op::JumpIfFalse(c, 0), cond.span))
        } else {
            None
        };
        self.enter_loop(label, mode)?;
        let terminated = self.block(body)?;
        let edges = self.loops.pop().unwrap();
        for &pc in &edges.continues {
            self.code[pc].op = Op::Jump(start);
        }
        if !terminated {
            self.emit(Op::Jump(start), s);
        }
        for e in &edges.breaks {
            self.patch(e.jump);
        }
        if let Some(exit) = exit {
            self.patch(exit);
        }
        Ok(edges)
    }

    pub(super) fn loop_expr(
        &mut self,
        label: Option<Token<'a>>,
        body: &[Stmt<'a>],
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Reg> {
        let inferring = self.infer_result;
        let edges = self.lower_loop(label, None, body, LoopMode::Value(expected), s)?;
        let void = self.types.lookup("void").ok_or_else(|| mismatch(s))?;
        // A diverging loop never reads the result. Give the unreachable
        // continuation a register with the type required by its context.
        if edges.breaks.is_empty() {
            let fallback = if inferring && !self.infer_result {
                self.result
            } else {
                void
            };
            let hint = expected.unwrap_or(Annotation::plain(fallback));
            let r = self.reg(hint.ty, s)?;
            self.known[r] = hint.exact;
            return Ok(r);
        }
        let ty = edges.breaks[0].value.map_or(void, |r| self.regs[r]);
        let dest = self.reg(ty, s)?;
        self.known[dest] = edges.breaks[0].value.and_then(|r| self.known[r]);
        for exit in edges.breaks {
            let span = self.code[exit.jump].span;
            if let Some(src) = exit.value {
                self.require(src, Annotation::plain(ty), span)?;
                if self.known[dest] != self.known[src] {
                    self.known[dest] = None;
                }
                self.code[exit.jump - 1].op = Op::Move(dest, src);
            } else if ty != void {
                return Err(diag("E202", "expected a value on every break", span));
            }
        }
        if ty == void {
            self.emit(Op::Pack(dest, 0, Box::new([])), s);
        }
        Ok(dest)
    }
}
