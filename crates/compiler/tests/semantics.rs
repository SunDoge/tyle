mod support;
use tyle_compiler::compile;
use tyle_vm::{Trap, Value};
fn run(src: &str) -> Result<Value, Trap> {
    support::run_main::<24>(src, 10000)
}
fn reject(src: &str, code: &str) {
    assert_eq!(compile(src.as_bytes()).expect_err(src).code, code, "{src}");
}

#[test]
fn comparison_is_a_type_property() {
    for x in ["Vec::<i64>()", "Map::<str,i64>()", "Ref(1)", "[] || 1"] {
        reject(&format!("fn f()->bool{{let a={x};a==a}}"), "E202");
    }
    reject(
        "#[pure] fn cmp()->bool{Vec::<i64>()==Vec::<i64>()} const V=cmp();fn main()->bool{V==cmp()}",
        "E202",
    );
    reject("fn f(x:Option<Vec<i64>>)->bool{x==x}", "E202");
    assert_eq!(
        run(r#"fn main()->bool{
        let a:Option<i64>=.Some(2);let b:Option<i64>=.None;
        let r:Result<str,i64>=.Ok("a"+"b");
        let left:Array<i64,2>=[2,3];let right:Array<i64,2>=[2,3];
        a!=b && (a,r,left)==(a,r,right) && r==Result::<str,i64>::Ok("ab")
    }"#),
        Ok(Value::Bool(true))
    );
}
#[test]
fn reference_receiver_observes_argument_updates() {
    let source = "struct C{n:i64}impl C{fn inc(&mut self)->i64{self.n+=1;self.n} fn keep(&mut self,x:i64){let _=x;}}";
    for expr in [
        "c.inc()",
        "if true {c=C{n:2};3}else{4}",
        "step(){c=C{n:2};3}",
    ] {
        assert_eq!(
            run(&format!(
                "{source} #[trailing] fn step(#[noescape] body:fn()->i64)->i64{{body()}}fn main()->i64{{let mut c=C{{n:1}};c.keep({expr});c.n}}"
            )),
            Ok(Value::I64(2))
        );
    }
    assert!(compile(b"struct C{} impl C{fn old(mut self){}}").is_err());
}

#[test]
fn fallible_reads_and_checked_indexing() {
    assert_eq!(
        run(r#"fn main()->bool{
        let xs=Vec::<i64>(4,5);
        let fixed:Array<i64,2>=[4,5];
        let m=Map::<str,i64>().put("x",4);
        xs.get(-1).is_none() && xs.get(2).is_none() && xs.get(1).unwrap_or(0)==5
        && fixed.get(2).is_none() && fixed.get(0).unwrap_or(0)==4
        && m.get("y").is_none() && m.get("x").unwrap_or(0)==m["x"]
        && b"abc".get(0).unwrap_or(0)==97u8 && b"".get(0).is_none()
    }"#),
        Ok(Value::Bool(true))
    );
    assert_eq!(run("fn main()->i64{Vec::<i64>()[0]}"), Err(Trap::Bounds));
    assert_eq!(
        run("fn main()->i64{Map::<i64,i64>()[0]}"),
        Err(Trap::Bounds)
    );
    assert_eq!(run("fn main()->i64{[1,2][2]}"), Err(Trap::Bounds));
    reject("fn main()->i64{let a:Array<i64,2>=[1,2];a[2]}", "E262");
}

#[test]
fn defaults_and_effects_compose() {
    let src = "interface A{fn f(x:i64=1)->i64;}interface B{fn f(x:i64=1)->i64;}interface C:A+B{}struct W{}impl W{fn f(self,x:i64)->i64{x}}fn run(w:C)->i64{w.f()}fn main()->i64{run(W{})}";
    assert_eq!(run(src), Ok(Value::I64(1)));
    reject(&src.replacen("=1", "=2", 1), "E235");
    for marker in ["", "#[no_suspend]"] {
        compile(format!("interface Draw{{#[no_suspend] fn draw();}} opaque W;impl W{{{marker} import fn draw(self);}}fn f(d:Draw){{d.draw();}}fn run(w:W){{f(w);}}").as_bytes()).unwrap();
    }
}
#[test]
fn reusable_json_defaults() {
    assert_eq!(
        run(
            r#"struct Config{#[json(default)] size:i64=-2,#[json(rename="s",default)] name:str="ok",#[json(default)] active:bool=true}
    fn main()->bool{let c=json::decode(Config,"{}");if c.is_err(){return false;}let d=c.unwrap_or(Config{});d.size == -2 && d.name=="ok" && d.active}"#
        ),
        Ok(Value::Bool(true))
    );
    reject("struct Bad{#[json(default)] x:i64}", "E242");
}
#[test]
fn named_function_as_callback() {
    assert_eq!(
        run(
            "fn add(n:i64)->i64{n+1} fn apply(f:fn(i64)->i64)->i64{f(41)} fn main()->i64{apply(add)}"
        ),
        Ok(Value::I64(42))
    );
    reject(
        "fn bad(n:bool)->i64{1}fn main(){let f:fn(i64)->i64=bad;}",
        "E202",
    );
    reject("fn f(n:Type<i64>){}fn main(){let g:fn(type)=f;}", "E202");
    reject(
        "fn pause(){yield;}#[no_suspend] fn run(){let f:fn()=pause; f();}",
        "E234",
    );
}
#[test]
fn deferred_receiver_uses_the_same_binding_and_default() {
    use tyle_vm::*;
    let m=compile(b"opaque Resource;impl Resource{import fn close(self,n:i64=2);}fn run(r:Resource){defer r.close();}").unwrap();
    let m = std::sync::Arc::new(m);
    let owner = m.clone();
    let binding = HostPtr::<std::sync::atomic::AtomicI64>::bind(m.registry(), "Resource").unwrap();
    let counter = std::sync::atomic::AtomicI64::new(0);
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let void = m.registry().lookup("void").unwrap();
    vm.runtime.grant(
        "Resource.close",
        &[binding.ty(), Type::I64],
        void,
        1,
        move |h, args| {
            let Value::I64(n) = args[1] else {
                unreachable!()
            };
            binding
                .get(h, args[0])?
                .fetch_add(n, std::sync::atomic::Ordering::SeqCst);
            h.pack(owner.registry(), void, 0, &[])
        },
    );
    let handle = binding.borrow(&mut vm.runtime.heap, &counter).unwrap();
    vm.call("run", &[handle], 1000).unwrap();
    assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[test]
fn unused_templates_are_checked_before_instantiation() {
    reject("fn bad<T>(x:T)->T{missing(x)}", "E201");
    reject("fn bad<T>(x:T)->T{1+false}", "E202");
    reject("fn bad<T>(x:T)->bool{return 42;}", "E202");
    reject("fn bad<T>(x:T)->T{let y=1;let y=2;x}", "E200");
    compile(b"fn forward<T>(x:T)->T{later(x)}fn later<T>(x:T)->T{x}fn callback<T>(f:fn(T)->T,x:T)->T{f(x)}").unwrap();
}

#[test]
fn json_default_cannot_shadow_a_field_default() {
    reject("struct Config{#[json(default=3)] size:i64=2}", "E242");
}

#[test]
fn collection_content_comparison_is_explicit_and_metered() {
    let src = r#"fn main()->bool{
        let a=Map::<str,i64>().put("a",1).put("b",2);
        let b=Map::<str,i64>().put("b",2).put("a",1);
        let c=Map::<str,i64>().put("a",1).put("c",2);
        let xs=Vec::<Option<i64>>(.Some(1),.None);
        a.content_eq(b) && !a.content_eq(c) && !a.content_eq(b.put("a",3))
        && xs.content_eq(xs) && !xs.content_eq(Vec::<Option<i64>>())
        && Vec::<str>("ab").content_eq(Vec::<str>("a"+"b"))
    }"#;
    assert_eq!(run(src), Ok(Value::Bool(true)));
    assert_eq!(support::run_main::<24>(src, 30), Err(Trap::OutOfFuel));
    reject(
        "fn main()->bool{let x=Vec::<&mut i64>();x.content_eq(x)}",
        "E202",
    );
    reject(
        "fn main()->bool{let _=Vec::<i8>();let _=Vec::<i16>();let _=Vec::<i32>();let _=Vec::<u8>();let _=Vec::<u16>();let _=Vec::<u32>();let _=Vec::<u64>();let _=Vec::<bool>();Vec::<i64>()==Vec::<i64>()}",
        "E202",
    );
}

#[test]
fn generic_signature_and_independent_calls_are_checked() {
    reject("fn bad<T>(x:Missing)->T{loop{}}", "E201");
    reject(
        "fn id(n:i64)->i64{n}fn bad<T>(x:T)->T{let _=id(false);x}",
        "E202",
    );
    reject(
        "fn id(n:i64)->i64{n}fn bad<T>(x:T)->T{let _=id();x}",
        "E203",
    );
    compile(b"fn f<T>(x:T)->i64{let cb:fn()->bool=[] || {return true;};1}fn main()->i64{f(42)}")
        .unwrap();
}

#[test]
fn language_guide_examples_typecheck() {
    let guide = include_str!("../../../docs/LANGUAGE.md");
    let mut blocks = 0;
    for block in guide.split("```").skip(1).step_by(2) {
        if let Some(src) = block
            .strip_prefix("tyl\n")
            .or_else(|| block.strip_prefix("tyle\n"))
        {
            compile(src.as_bytes()).unwrap_or_else(|d| panic!("{d}\n{src}"));
            blocks += 1;
        }
    }
    assert!(blocks >= 26);
}

#[test]
fn inherited_defaults_are_independent_of_spelling_and_field_order() {
    let src = r#"struct Options{a:i64,b:bool}
    interface A{fn size(o:Options=.{a:1,b:true},n:i64=2)->i64;}
    interface B{fn size(o:Options=.{b:true,a:1},n:i64=2i64)->i64;}
    interface C:A+B{}
    struct W{}
    impl W{fn size(self,opts:Options=.{a:3,b:false},k:i64=0)->i64{opts.a+k}}
    fn call(c:C)->i64{c.size()}
    fn main()->i64{call(W{})}"#;
    assert_eq!(run(src), Ok(Value::I64(3)));
    reject(&src.replace("b:true,a:1", "b:false,a:1"), "E235");
    reject(&src.replace("n:i64=2i64", "x:i64=2i64"), "E235");
}

#[test]
fn content_equality_across_gc_and_constant_evaluation() {
    use tyle_vm::*;
    let module=compile(b"#[pure] fn cmp()->bool{Vec::<i64>().content_eq(Vec::<i64>())}const C=cmp();fn make()->Vec<i64>{Vec::<i64>()}fn compare(v:Vec<i64>)->bool{C && v.content_eq(make())}").unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let xs = vm.call("make", &[], 100).unwrap();
    vm.runtime.collect(&[xs]);
    assert_eq!(vm.call("compare", &[xs], 1000), Ok(Value::Bool(true)));
}

#[test]
fn changing_grants_invalidates_the_entire_link_check() {
    use tyle_vm::{Frame, Runtime, Slot, Type, Vm};
    let m = compile(b"import fn ext()->i64; fn main()->i64 { 42 }").unwrap();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime
        .grant("ext", &[], Type::I64, 1, |_, _| Ok(Value::I64(1)));
    for _ in 0..2 {
        assert_eq!(vm.call("main", &[], 10), Ok(Value::I64(42)));
    }
    vm.runtime
        .grant("ext", &[], Type::Bool, 1, |_, _| Ok(Value::Bool(true)));
    assert_eq!(
        vm.call("main", &[], 10).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    vm.runtime = Runtime::default();
    assert_eq!(
        vm.call("main", &[], 10).unwrap_err().trap,
        Trap::PermissionDenied
    );
}

#[test]
fn vec_ends_do_not_charge_for_unread_elements() {
    use tyle_vm::{Frame, Slot};
    let module =
        compile(b"fn ends(v:Vec<i64>)->i64 { v.first().unwrap_or(0) + v.last().unwrap_or(0) }")
            .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    let mut vm = tyle_vm::Vm::new(&module, &mut slots, &mut frames);
    let array = module.registry().lookup("Vec<i64>").unwrap();
    let values = vec![Value::I64(21); 4096];
    let xs = vm
        .runtime
        .heap
        .array(module.registry(), array, &values)
        .unwrap();
    // Account for host allocation before measuring the two reads.
    vm.runtime.collect(&[xs]);
    assert_eq!(vm.call("ends", &[xs], 100), Ok(Value::I64(42)));
}
