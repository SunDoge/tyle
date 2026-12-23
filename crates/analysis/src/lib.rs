//! Read-only checks. Enable Project::enable_index before compiling for source lints.
//! Host policies are advisory and never grant runtime permissions.
use petgraph::{graph::DiGraph, visit::Dfs};
use std::collections::{BTreeMap, BTreeSet};
use tyle_compiler::{
    ProjectIndex,
    inspect::{self, Report},
};
use tyle_ir::{Span, VerifiedModule};

#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
}

pub fn lints(index: &ProjectIndex) -> Vec<Finding> {
    let mut results = vec![];
    let mut unused = |code, kind: &str, span, name: &str| {
        if !name.starts_with('_') {
            results.push(Finding {
                code,
                message: format!("unused {kind} `{name}`"),
                span,
            });
        }
    };
    for (span, name) in index.unused_bindings() {
        unused("unused_variable", "variable", span, name);
    }
    for (span, name) in index.unused_imports() {
        unused("unused_import", "import", span, name);
    }
    results.extend(index.unreachable_statements().map(|span| Finding {
        code: "unreachable_code",
        message: "unreachable statement".into(),
        span,
    }));
    results.sort_by_key(|f| f.span.start);
    results
}

/// Shared typed calls for host-defined checks. Roots follow inspect semantics.
pub struct Analysis<'a> {
    report: Report<'a>,
    callers: DiGraph<&'a str, ()>,
    ids: BTreeMap<&'a str, petgraph::graph::NodeIndex>,
}

impl<'a> Analysis<'a> {
    pub fn new(
        module: &'a VerifiedModule,
        roots: &[&str],
    ) -> Result<Self, tyle_compiler::Diagnostic> {
        let report = inspect::analyze(module, roots)?;
        let mut callers = DiGraph::with_capacity(report.functions.len(), report.calls.len());
        let ids: BTreeMap<_, _> = report
            .functions
            .iter()
            .map(|&name| (name, callers.add_node(name)))
            .collect();
        for c in &report.calls {
            if c.host.is_none() {
                callers.add_edge(ids[c.target], ids[c.caller], ());
            }
        }
        Ok(Self {
            report,
            callers,
            ids,
        })
    }
    pub fn report(&self) -> &Report<'a> {
        &self.report
    }

    /// All functions transitively calling a matching host, including private
    /// functions outside the requested roots. Dynamic reachability is separate.
    pub fn requiring(&self, matches: impl Fn(&str) -> bool) -> BTreeSet<&'a str> {
        let mut dfs = Dfs::empty(&self.callers);
        for c in &self.report.calls {
            if c.host.is_some_and(&matches) {
                dfs.stack.push(self.ids[c.caller]);
            }
        }
        let mut result = BTreeSet::new();
        while let Some(id) = dfs.next(&self.callers) {
            result.insert(self.callers[id]);
        }
        result
    }

    /// Host rules receive resolved calls with argument types and known constants.
    pub fn check_calls(
        &self,
        mut rule: impl FnMut(&inspect::Call<'a>) -> Option<Finding>,
    ) -> Vec<Finding> {
        self.report.calls.iter().filter_map(&mut rule).collect()
    }

    pub fn denied_hosts(&self, denied: &BTreeSet<&str>) -> Vec<Finding> {
        // Explain the first site only. Traversing once per site would be quadratic.
        let mut explain = true;
        let mut seen = BTreeSet::new();
        let mut findings = self.check_calls(|call| {
            let name = call.host?;
            if !call.reachable || !denied.contains(name) {
                return None;
            }
            seen.insert(name);
            let mut message = format!("forbidden host call `{name}` in `{}`", call.caller);
            if explain {
                explain = false;
                let mut dfs = Dfs::new(&self.callers, self.ids[call.caller]);
                while let Some(id) = dfs.next(&self.callers) {
                    let root = self.callers[id];
                    if self.report.entries.contains(root) {
                        message.push_str(&format!(" (reachable from `{root}`)"));
                        break;
                    }
                }
            }
            Some(Finding {
                code: "denied_host",
                message,
                span: Span {
                    start: call.start,
                    end: call.end,
                },
            })
        });
        // An import may itself be an entry or a dynamic target without a call site.
        for &name in &self.report.host_functions.reachable {
            if denied.contains(name) && !seen.contains(name) {
                findings.push(Finding {
                    code: "denied_host",
                    message: format!("reachable forbidden host `{name}`"),
                    span: Span::default(),
                });
            }
        }
        findings
    }
}
