//! Plico owns the vocabulary. The compiler knows only about function attributes.
use super::*;
use tyle::{
    extension::{Compiler, Expr, Expression as E, FunctionView, Infix, Statement as S, Stmt},
    vm::Bin,
};

// Typed signatures for the declarative functions. These private helpers are
// checked by ordinary Tyle rules. Rendering consumes the extracted plan only.
const UI: &str = r#"
#[trailing] fn column(gap:i64, #[noescape] body:fn()) { body(); }
#[trailing] fn row(gap:i64, height:i64, #[noescape] body:fn()) { body(); }
fn text(label:str) {}
fn button(label:str) {}
"#;

#[path = "component_core.rs"]
mod core;
use self::core::{Check, Component, integer, invalid, literal, named, one, statement};

fn block<'a>(e: &'a Expr<'a>, expected: &str) -> Check<(&'a [Expr<'a>], &'a [Stmt<'a>])> {
    if let E::Trailing(name, args, params, body) = &e.kind
        && *name == expected
        && params.is_empty()
    {
        return Ok((args, body));
    }
    Err(invalid(
        e.span,
        "expected column { for ... { row { ... } } }",
    ))
}
fn args<'a>(e: &'a Expr<'a>, expected: &str) -> Check<&'a [Expr<'a>]> {
    if let E::Call(name, args) = &e.kind
        && *name == expected
    {
        return Ok(args);
    }
    Err(invalid(
        e.span,
        "expected interpolated text followed by a button",
    ))
}

#[path = "immediate.rs"]
pub mod immediate;

struct Layout {
    style: Style,
    dynamic: std::ops::Range<usize>,
    binding: String,
    action: Option<String>,
}

fn extract(f: FunctionView<'_>, rows: usize, immediate: bool) -> Check<Layout> {
    let [(row_count, a), (revision, b)] = f.params else {
        return Err(invalid(f.span, "expected rows and revision"));
    };
    if a.ty != Type::I64 || b.ty != Type::I64 || f.module.registry().name(f.result.ty) != "void" {
        return Err(invalid(f.span, "component expects fn(i64, i64) -> void"));
    }
    let col = one(f.body, f.span)?;
    let ([gap], body) = block(col, "column")? else {
        return Err(invalid(col.span, "expected column gap"));
    };
    let [
        Stmt {
            kind: S::For(None, vars, range, inner),
            ..
        },
    ] = body
    else {
        return Err(invalid(col.span, "expected a single row loop"));
    };
    let ([index], E::Range(start, end, false)) = (vars.as_slice(), &range.kind) else {
        return Err(invalid(range.span, "expected 0..rows"));
    };
    integer(start, 0, 0)?;
    named(end, row_count.text)?;
    let row = one(inner, range.span)?;
    let ([spacing, height], [binding, label, button]) = block(row, "row")? else {
        return Err(invalid(row.span, "expected one binding, text and button"));
    };
    let S::Bind(false, value, _, expr) = &binding.kind else {
        return Err(invalid(binding.span, "expected an immutable binding"));
    };
    let E::Conditional(test, yes, no) = &expr.kind else {
        return Err(invalid(expr.span, "expected conditional row binding"));
    };
    let E::Binary(Infix::Basic(op), left, right) = &test.kind else {
        return Err(invalid(test.span, "expected row index equality"));
    };
    named(left, index.text)?;
    let dynamic = match op {
        Bin::Eq => {
            let start = integer(right, 0, rows as i64 - 1)? as usize;
            start..start + 1
        }
        Bin::Lt if immediate => 0..integer(right, 1, rows as i64)? as usize,
        _ => return Err(invalid(test.span, "expected a static row selector")),
    };
    integer(one(no, expr.span)?, 0, 0)?;
    let call = one(yes, expr.span)?;
    let E::Call(name, inputs) = &call.kind else {
        return Err(invalid(call.span, "expected a public binding function"));
    };
    let inputs = if immediate {
        let [item, rest @ ..] = inputs.as_slice() else {
            return Err(invalid(call.span, "expected row input"));
        };
        named(item, index.text)?;
        rest
    } else {
        inputs.as_slice()
    };
    let [input] = inputs else {
        return Err(invalid(call.span, "expected one revision argument"));
    };
    named(input, revision.text)?;
    if index.text == revision.text
        || value.text == index.text
        || call.ty() != Some(Type::I64)
        || !f.module.registry().is_public(name)
        || !f.module.function(name).is_some_and(|b| {
            b.params == 1 + usize::from(immediate)
                && b.regs[..b.params].iter().all(|t| *t == Type::I64)
                && b.result == Type::I64
        })
    {
        return Err(invalid(
            call.span,
            "expected a public i64 binding with unshadowed inputs",
        ));
    }
    let label_expr = statement(label)?;
    let label_expr = if immediate {
        immediate::receiver(label_expr, "show")?
    } else {
        label_expr
    };
    let [text] = args(label_expr, "text")? else {
        return Err(invalid(label.span, "expected one label"));
    };
    let [prefix, i, separator, v] = args(text, "fmt#pieces")? else {
        return Err(invalid(
            text.span,
            "expected prefix, index, separator and value",
        ));
    };
    for (part, name) in [(i, index.text), (v, value.text)] {
        let [input] = args(part, "fmt#display")? else {
            return Err(invalid(part.span, "expected unformatted binding"));
        };
        named(input, name)?;
    }
    let (button_expr, action) = if immediate {
        immediate::interaction(button, index.text)?
    } else {
        (statement(button)?, None)
    };
    let [caption] = args(button_expr, "button")? else {
        return Err(invalid(button.span, "expected button caption"));
    };
    Ok(Layout {
        style: Style {
            column: integer(gap, 0, 4096)? as f32,
            gap: integer(spacing, 0, 4096)? as f32,
            height: integer(height, 1, 4096)? as f32,
            prefix: literal(prefix)?,
            separator: literal(separator)?,
            button: literal(caption)?,
        },
        dynamic,
        binding: name.to_string(),
        action,
    })
}

fn manual_ops(f: FunctionView<'_>, rows: usize) -> Check<Vec<Op>> {
    let Layout {
        style,
        dynamic,
        binding,
        ..
    } = extract(f, rows, false)?;
    Ok(vec![
        Op::Column(style.column as i64),
        Op::RepeatRow {
            gap: style.gap as i64,
            height: style.height as i64,
        },
        Op::Label {
            prefix: style.prefix,
            separator: style.separator,
            dynamic_row: dynamic.start as i64,
            binding,
        },
        Op::Button(style.button),
    ])
}

pub(crate) fn compile(source: &str, rows: usize) -> Result<Template, Box<dyn std::error::Error>> {
    let mut compiler = Compiler::default();
    compiler.register(Component::new(move |f| manual_ops(f, rows)))?;
    let (module, mut artifacts) = compiler.compile(format!("{source}\n{UI}"))?;
    let ops = artifacts
        .take::<Component<Vec<Op>>>("list")
        .ok_or("missing #[component] fn list")?;
    let slots = vec![Slot::default(); module.slots_for_depth(64).unwrap()];
    Template::from_ops(
        Module::from_verified(module),
        ops,
        rows,
        slots,
        vec![Frame::default(); 64],
    )
}

pub(crate) fn compare_load(rows: usize) {
    println!("iteration,mode,ns");
    for i in 0..210 {
        for j in 0..2 {
            let auto = (i + j) % 2 == 0;
            let start = Instant::now();
            let plan = if auto {
                compile(include_str!("component.tyl"), rows)
            } else {
                Template::compile(include_str!("template.tyl"), rows)
            }
            .unwrap();
            let elapsed = start.elapsed().as_nanos();
            std::hint::black_box(plan);
            if i >= 10 {
                println!(
                    "{},{},{elapsed}",
                    i - 10,
                    if auto { "auto" } else { "template" }
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE: &str = include_str!("component.tyl");

    #[test]
    fn extracted_and_handwritten_plans_match() {
        let mut hand = Template::compile(include_str!("template.tyl"), 1000).unwrap();
        let mut auto = compile(SOURCE, 1000).unwrap();
        assert_eq!(auto.style, hand.style);
        let (mut a, mut b) = (Retained::new(1000), Retained::new(1000));
        for revision in [0, 1, 2, 42] {
            hand.update(&mut a, revision);
            auto.update(&mut b, revision);
            assert_eq!(a.values, b.values);
            assert_eq!(a.versions, b.versions);
        }
    }
    #[test]
    fn extract_renamed_input_and_changed_layout() {
        let changed = SOURCE
            .replace("item", "index")
            .replace("Open", "Edit")
            .replace("4, 24", "8, 30")
            .replace("== 0", "== 65")
            .replace("counter", "count")
            .replace("    revision\n", "    revision + 7\n");
        let mut auto = compile(&changed, 1000).unwrap();
        assert_eq!((auto.style.gap, auto.style.height), (8., 30.));
        assert_eq!(auto.style.button, "Edit");
        let mut list = Retained::new(1000);
        auto.update(&mut list, 0);
        auto.update(&mut list, 2);
        assert_eq!(list.values[65], 9);
        assert_eq!(list.versions[1], 2);
        assert_eq!(list.versions[0], 0);
    }
    #[test]
    fn refuse_unsupported_semantics() {
        for invalid in [
            SOURCE.replace("== 0", "== 1000"),
            SOURCE.replace("0..rows", "1..rows"),
            SOURCE.replace("column(2)", "column(revision)"),
            SOURCE.replace("button(\"Open\");", "button(\"Open\"); button(\"More\");"),
            SOURCE.replace("counter(revision)", "counter(item)"),
            SOURCE.replace("else { 0 }", "else { 3 }"),
            SOURCE.replace("pub fn counter", "fn counter"),
        ] {
            let Err(error) = compile(&invalid, 1000) else {
                panic!("accepted {invalid}")
            };
            let d = error.downcast_ref::<tyle::Diagnostic>().unwrap();
            assert_eq!(d.code, "PL001", "{d}");
            assert!(d.span.start < d.span.end && d.span.end <= invalid.len());
        }
    }
}
