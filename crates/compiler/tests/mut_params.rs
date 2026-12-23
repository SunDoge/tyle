mod support;
use tyle_compiler::compile;
use tyle_vm::Value;

fn check(src: &str, n: i64) {
    assert_eq!(support::run_main::<32>(src, 10000), Ok(Value::I64(n)));
}

#[test]
fn generic_swap_and_named_writeback() {
    check(include_str!("../../../examples/mut_params.tyl"), 42);
    check(
        "fn f(mut a:i64,b:i64,mut c:bool)->i64{c=true; a+=b;return a+1;}fn main()->i64{let mut x=2;let mut y=false;let z=f(c:mut y,b:x,a:mut x);if y{x+z}else{0}}",
        9,
    );
}

#[test]
fn reads_are_snapshots_and_reborrowing_is_local() {
    check(
        "fn inc(mut n:i64)->i64{n+=1;n}fn sum(a:i64,b:i64)->i64{a*10+b}fn main()->i64{let mut x=1;sum(x,inc(mut x))+x}",
        14,
    );
    check(
        "fn add(mut n:i64,by:i64=1){n+=by;}fn twice(mut x:i64){add(mut x,x);add(mut x);}fn main()->i64{let mut n=20;twice(mut n);n}",
        41,
    );
    check(
        "fn inc(mut x:i64)->i64{x+=1;x}fn main()->i64{let mut n=20;n+inc(mut n)}",
        41,
    );
}

#[test]
fn early_returns_propagation_and_recursive_forwarding() {
    check(
        "fn down(mut x:i64)->i64{if x<2{return x;}x-=1;down(mut x)}fn main()->i64{let mut x=6;let y=down(mut x);x+y}",
        2,
    );
    check(
        "fn fail()->Result<i64,i64>{.Err(9)}fn f(mut x:i64)->Result<i64,i64>{x=42;let y=fail()?;.Ok(y)}fn main()->i64{let mut x=0;let _=f(mut x);x}",
        42,
    );
}

#[test]
fn mutable_receiver_and_parameter_share_write_guards() {
    let pre = "struct C{n:i64} impl C{fn inc(mut self)->i64{self=C{n:self.n+1};self.n}fn keep(mut self,i:i64){let _=i;}}fn go(mut c:C,by:i64)->i64{c=C{n:c.n+by};c.inc()}";
    check(
        &format!("{pre}fn main()->i64{{let mut c=C{{n:20}};let _=go(mut c,c.n);c.n}}"),
        41,
    );
    for expr in [
        "let _=go(mut c,c.inc());",
        "c.keep(go(mut c,1));",
        "let _=go(mut c,go(mut c,2));",
        "let _=go(mut c,if true {c=C{n:2};1}else{0});",
    ] {
        let src = format!("{pre}fn main(){{let mut c=C{{n:1}};{expr}}}");
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E265", "{src}");
    }
}

#[test]
fn reject_bad_targets_and_escapes() {
    for (stmt, code) in [
        ("inc(x);", "E268"),
        ("inc(mut y);", "E206"),
        ("inc(mut 1);", "E268"),
        ("inc(mut x+1);", "E268"),
        ("inc(mut z);", "E202"),
        ("read(mut x);", "E268"),
        ("pair(mut x,mut x);", "E265"),
        ("task inc(mut x);", "E236"),
        ("let f:fn(i64)->void=inc;", "E202"),
    ] {
        let src = format!(
            "fn inc(mut x:i64){{x+=1;}}fn read(x:i64){{}}fn pair(mut a:i64,mut b:i64){{}}fn main(){{let mut x=1;let y=1;let mut z=false;{stmt}}}"
        );
        let e = compile(src.as_bytes()).expect_err(&src);
        assert_eq!(e.code, code, "{src}");
    }
    for src in [
        "fn f(mut a:i64=1){}",
        "import fn f(mut x:i64);",
        "fn f(mut x:i64){} fn g(x:i64){f(mut x);}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn generic_writeback_is_checked_before_specialization() {
    for (args, code) in [
        ("a,mut b", "E268"),
        ("mut a,mut a", "E265"),
        ("mut a,mut b", "E206"),
    ] {
        let src = format!(
            "fn pair<T>(mut a:T,mut b:T){{}}fn main(){{let mut a=1;let b=2;pair({args});}}"
        );
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, code, "{src}");
    }
}

#[test]
fn forward_mut_self_and_update_a_copy() {
    check(
        "struct C{n:i64} fn reset(mut c:C){c=C{n:40};}impl C{fn update(mut self){reset(mut self);}}fn main()->i64{let a=C{n:2};let mut b=a;b.update();a.n+b.n}",
        42,
    );
}
