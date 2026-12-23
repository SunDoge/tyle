use tyle_analysis::{Analysis, Finding, lints};
use tyle_compiler::{Project, compile_ir};
use tyle_ir::Span;

#[test]
fn recursive_host_effect_and_custom_rule() {
    let module = compile_ir(
        br#"
        import fn fetch(url:str)->i64;
        import fn read()->i64;
        fn load(n:i64)->i64{if n<1{return fetch("url");} retry(n-1)}
        fn retry(n:i64)->i64{load(n)}
        fn unused()->i64{read()}
        fn main()->i64{load(2)}
    "#,
    )
    .unwrap();
    let a = Analysis::new(&module, &[]).unwrap();
    assert_eq!(
        a.requiring(|h| h == "fetch"),
        ["main", "load", "retry"].into()
    );
    assert!(a.denied_hosts(&["read"].into()).is_empty());
    assert_eq!(a.denied_hosts(&["fetch"].into()).len(), 1);
    let findings = a.check_calls(|c| {
        (c.host == Some("fetch") && c.arguments[0].ty == "str" && c.arguments[0].constant.is_some())
            .then(|| Finding {
                code: "example::literal",
                message: "literal URL".into(),
                span: Span {
                    start: c.start,
                    end: c.end,
                },
            })
    });
    assert_eq!(findings.len(), 1);
}

#[test]
fn dynamic_import_is_not_ignored() {
    let m = compile_ir(
        br#"import fn read(n:i64)->i64;
        fn apply(f:fn(i64)->i64)->i64{f(3)}
        fn helper(x:i64)->i64{read(x)}
        fn main()->i64{apply(helper)}"#,
    )
    .unwrap();
    let a = Analysis::new(&m, &[]).unwrap();
    assert!(!a.denied_hosts(&["read"].into()).is_empty());
}

#[test]
fn scopes_and_index_reset() {
    let mut p = Project::default();
    p.enable_index();
    p.compile_file(
        b"fn main()->i64{let x=1;{let x=2;let _=x;}return 42;}",
        true,
    )
    .unwrap();
    let result = lints(p.index().unwrap());
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].span.start, 19);
    p.compile_file(b"fn main()->i64{let x=42; x}", true)
        .unwrap();
    assert!(lints(p.index().unwrap()).is_empty());
    assert_eq!(
        p.compile_file(
            b"fn val()->Result<i64,i64>{.Ok(42)} fn main(){val();}",
            true
        )
        .unwrap_err()
        .code,
        "E232"
    );
}
