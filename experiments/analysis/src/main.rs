//! Offline experiment: no script or imported function is executed.
use codespan_reporting::{
    diagnostic::{Diagnostic, Label},
    files::SimpleFile,
    term,
};
use petgraph::{graph::DiGraph, visit::Dfs};
use std::{collections::BTreeMap, hint::black_box, time::Instant};
use tyle_compiler::{
    compile_ir,
    inspect::{Report, analyze},
};

const POLICY: &str = include_str!("../policy.tyl");
type Pair = (usize, usize);
type Solver = fn(&Facts) -> Vec<Pair>;

// Propagate each host requirement backwards to all callers, including
// functions outside main's call tree. Edges are (callee, caller).
struct Facts {
    count: usize,
    edges: Vec<Pair>,
    seeds: Vec<Pair>,
}

fn facts(report: &Report) -> Facts {
    let ids: BTreeMap<_, _> = report
        .functions
        .iter()
        .enumerate()
        .map(|(i, &name)| (name, i))
        .collect();
    let mut f = Facts {
        count: ids.len(),
        edges: vec![],
        seeds: vec![],
    };
    for c in &report.calls {
        let caller = ids[c.caller];
        match c.host {
            Some("fetch") => f.seeds.push((caller, 0)),
            Some("read") => f.seeds.push((caller, 1)),
            Some(other) => panic!("fixture has no policy for {other}"),
            None => f.edges.push((ids[c.target], caller)),
        }
    }
    f
}

fn walk(f: &Facts) -> Vec<Pair> {
    let mut rev = vec![vec![]; f.count];
    for &(a, b) in &f.edges {
        rev[a].push(b);
    }
    propagate(f, |node| &rev[node])
}

fn compact(f: &Facts) -> Vec<Pair> {
    // Prefix sums give the end of each adjacency list. Fill backwards,
    // leaving the start offsets in the same array.
    let mut offsets = vec![0usize; f.count + 1];
    for &(a, _) in &f.edges {
        offsets[a] += 1;
    }
    for i in 1..=f.count {
        offsets[i] += offsets[i - 1];
    }
    let mut parents = vec![0; f.edges.len()];
    for &(a, b) in &f.edges {
        offsets[a] -= 1;
        parents[offsets[a]] = b;
    }
    propagate(f, |node| &parents[offsets[node]..offsets[node + 1]])
}

fn propagate<'a>(f: &Facts, parents: impl Fn(usize) -> &'a [usize]) -> Vec<Pair> {
    let mut seen = vec![[false; 2]; f.count];
    let mut stack = f.seeds.clone();
    let mut out = vec![];
    while let Some((node, cap)) = stack.pop() {
        if std::mem::replace(&mut seen[node][cap], true) {
            continue;
        }
        out.push((node, cap));
        stack.extend(parents(node).iter().map(|&parent| (parent, cap)));
    }
    out.sort_unstable();
    out
}

fn graph(f: &Facts) -> Vec<Pair> {
    let mut g = DiGraph::<(), ()>::with_capacity(f.count + 2, f.edges.len() + f.seeds.len());
    let nodes: Vec<_> = (0..f.count + 2).map(|_| g.add_node(())).collect();
    for &(a, b) in &f.edges {
        g.add_edge(nodes[a], nodes[b], ());
    }
    for &(node, cap) in &f.seeds {
        g.add_edge(nodes[f.count + cap], nodes[node], ());
    }
    let mut out = vec![];
    for cap in 0..2 {
        let mut dfs = Dfs::new(&g, nodes[f.count + cap]);
        while let Some(n) = dfs.next(&g) {
            if n.index() < f.count {
                out.push((n.index(), cap));
            }
        }
    }
    out.sort_unstable();
    out
}

fn frog(f: &Facts) -> Vec<Pair> {
    let edges = datafrog::Relation::from_vec(f.edges.clone());
    let mut iteration = datafrog::Iteration::new();
    let needs = iteration.variable::<Pair>("needs");
    needs.extend(f.seeds.iter().copied());
    while iteration.changed() {
        needs.from_join(&needs, &edges, |_, &cap, &parent| (parent, cap));
    }
    needs.complete().elements
}

fn diagnostic(r: &Report, needs: &[Pair]) -> String {
    let main = r.functions.iter().position(|&name| name == "main").unwrap();
    if !needs.contains(&(main, 0)) {
        return String::new();
    }
    let site = r
        .calls
        .iter()
        .find(|c| c.reachable && c.host == Some("fetch"))
        .unwrap();
    assert_eq!(site.arguments[0].ty, "str");
    let d = Diagnostic::error()
        .with_code("policy::network")
        .with_message("main requires network access")
        .with_label(
            Label::primary((), site.start..site.end).with_message("fetch requires network"),
        );
    term::emit_into_string(
        &Default::default(),
        &SimpleFile::new("policy.tyl", POLICY),
        &d,
    )
    .unwrap()
}

fn fixture(n: usize, branch: bool) -> String {
    use std::fmt::Write;
    let mut s = String::from(
        "import fn fetch(url:str)->i64; import fn read(path:str)->i64; fn main()->i64{node0()}",
    );
    for i in 0..n {
        write!(s, "fn node{i}()->i64{{").unwrap();
        let child = if branch { 2 * i + 1 } else { i + 1 };
        if child >= n {
            s.push_str(if i % 2 == 0 {
                "read(\"x\")"
            } else {
                "fetch(\"x\")"
            });
        } else {
            write!(s, "node{child}()").unwrap();
            if branch && child + 1 < n {
                write!(s, "+node{}()", child + 1).unwrap();
            }
        }
        s.push('}');
    }
    s
}

const SOLVERS: [(&str, Solver); 4] = [
    ("Vec", walk),
    ("CSR", compact),
    ("petgraph", graph),
    ("Datafrog", frog),
];
fn main() {
    for (name, src) in [
        ("policy", POLICY.to_owned()),
        ("chain", fixture(255, false)),
        ("tree", fixture(255, true)),
    ] {
        let module = compile_ir(src.as_bytes()).unwrap();
        let r = analyze(&module, &["main"]).unwrap();
        let f = facts(&r);
        let expected = walk(&f);
        if name == "policy" {
            println!("{}", diagnostic(&r, &expected));
        }
        println!(
            "{name}: {} edges, {} seeds, {} results",
            f.edges.len(),
            f.seeds.len(),
            expected.len()
        );
        for (label, solve) in SOLVERS {
            assert_eq!(solve(&f), expected);
            let mut samples = [0.; 11];
            for sample in &mut samples {
                let start = Instant::now();
                for _ in 0..100 {
                    black_box(solve(black_box(&f)));
                }
                *sample = start.elapsed().as_secs_f64() * 1e6 / 100.;
            }
            samples.sort_by(f64::total_cmp);
            println!("{label}: {:.3} us", samples[5]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recursive_and_unreachable() {
        let m = compile_ir(POLICY.as_bytes()).unwrap();
        let r = analyze(&m, &["main"]).unwrap();
        let f = facts(&r);
        assert_eq!(r.host_functions.reachable, ["fetch"].into());
        for (_, solve) in SOLVERS {
            let out: Vec<_> = solve(&f)
                .into_iter()
                .map(|(i, cap)| (*r.functions.iter().nth(i).unwrap(), cap))
                .collect();
            assert_eq!(out, [("load", 0), ("main", 0), ("retry", 0), ("unused", 1)]);
        }
        assert!(diagnostic(&r, &[]).is_empty());
        assert!(diagnostic(&r, &frog(&f)).contains("\"图标\" |> fetch()"));
    }

    #[test]
    fn duplicated_edges_and_multiple_effects() {
        let f = Facts {
            count: 4,
            edges: vec![(0, 1), (0, 1), (1, 2), (2, 1)],
            seeds: vec![(0, 0), (0, 0), (2, 1)],
        };
        for (_, solve) in SOLVERS {
            assert_eq!(solve(&f), [(0, 0), (1, 0), (1, 1), (2, 0), (2, 1)]);
        }
    }
}
