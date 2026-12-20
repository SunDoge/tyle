use std::{hint::black_box, time::Instant};
use tyle_vm::*;

pub struct Case {
    pub m: VerifiedModule,
    pub result: Value,
    pub slots: usize,
    pub count: usize,
    pub heap: Storage,
    pub rounds: usize,
    input: Option<Input>,
}
enum Input {
    Path,
    Key,
    Width,
    Array,
    Index,
}
pub const DEPTH: usize = 128;
pub const FUEL: u64 = 100_000;
pub fn case() -> Case {
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap();
    let input = match name.as_str() {
        "path_arg" => Some(Input::Path),
        "map_arg" => Some(Input::Key),
        "layout_arg" => Some(Input::Width),
        "array_get_arg" => Some(Input::Index),
        "array_arg" => Some(Input::Array),
        _ => None,
    };
    let (src, result) = match name.as_str() {
        "layout_arg" => (include_str!("layout.tyl"), Value::I64(304)),
        "path_arg" => (
            r#"fn main(root:str)->bool {let path=root+"/lib"+"/user.tyl";return path=="out/lib/user.tyl";}"#,
            Value::Bool(true),
        ),
        "map_arg" => (
            r#"fn main(key:str)->i64{let m=Map<str,i64>().put("one",1).put("two",2);return m.get(key);}"#,
            Value::I64(2),
        ),
        "short" => ("fn main()->i64{return 42;}", Value::I64(42)),
        "path" => (
            r#"fn main()->bool {let root="out";let path=root+"/lib"+"/user.tyl";return path=="out/lib/user.tyl";}"#,
            Value::Bool(true),
        ),
        "provider" => (
            r#"struct CppInfo { include:str }
 fn main()->bool{return match dep::get(CppInfo){Result<CppInfo,str>::Ok(info)=>info.include=="include",Result<CppInfo,str>::Err(_)=>false};}"#,
            Value::Bool(true),
        ),
        "host" => (
            "import fn inc(x:i64)->i64;fn main()->i64{return inc(41);}",
            Value::I64(42),
        ),
        "loop" => (include_str!("../../../../examples/sum.tyl"), Value::I64(45)),
        "float1000" => (
            "fn main()->bool{let mut i=0.25;let mut sum=0.125;while i<1000.0{sum=sum+i;i=i+1.0;}return sum==499750.125;}",
            Value::Bool(true),
        ),
        "pipeline" => (
            "fn main()->i64{return (0..1000).filter(|i| i<500).map(|i| i*i).sum();}",
            Value::I64(41541750),
        ),
        "range1000" => (
            "fn main()->i64{let mut sum=0;for i in 0..1000{sum=sum+i;}return sum;}",
            Value::I64(499500),
        ),
        "loop1000" => (
            "fn main()->i64{let mut i=0;let mut sum=0;while i<1000{sum=sum+i;i=i+1;}return sum;}",
            Value::I64(499500),
        ),
        "fib" => (
            "fn fib(i:i64)->i64{if i<2{return i;}return fib(i-1)+fib(i-2);}fn main()->i64{return fib(12);}",
            Value::I64(144),
        ),
        "array_get_arg" => (
            "fn main(i:i64)->i64{let a=Vec<i64>(i,20,30,40,50,60);return a.get(i);}",
            Value::I64(0),
        ),
        "array_arg" => (
            "fn main(w:i64)->i64{let a=Vec<i64>(w,1,2,3,4,5);return a.get(0)+a.get(5);}",
            Value::I64(325),
        ),
        "branch" => (
            "fn main()->i32{let mut i=0i32;let mut sum=0i32;while i<1000{if i<500{sum=sum+i;}else{sum=sum-i;}i=i+1;}return sum;}",
            Value::I32(-250000),
        ),
        "blend" => (
            "fn main()->f32{let mut i=0f32;let mut sum=0f32;while i<1000.0{sum=sum*0.5+i;i=i+1.0;}return sum;}",
            Value::F32(1996.0),
        ),
        "i8_loop" => (
            "fn main()->i8{let mut i=0i8;let mut sum=0i8;while i<100i8{sum=sum+1;i=i+1i8;}return sum;}",
            Value::I8(100),
        ),
        "u8_loop" => (
            "fn main()->u8{let mut i=0u8;let mut sum=0u8;while i<100u8{sum=sum+1;i=i+1u8;}return sum;}",
            Value::U8(100),
        ),
        "i16_loop" => (
            "fn main()->i16{let mut i=0i16;let mut sum=0i16;while i<200i16{sum=sum+i;i=i+1i16;}return sum;}",
            Value::I16(19900),
        ),
        "u16_loop" => (
            "fn main()->u16{let mut i=0u16;let mut sum=0u16;while i<200u16{sum=sum+i;i=i+1u16;}return sum;}",
            Value::U16(19900),
        ),
        "i32_loop" => (
            "fn main()->i32{let mut i=0i32;let mut sum=0i32;while i<1000i32{sum=sum+i;i=i+1i32;}return sum;}",
            Value::I32(499500),
        ),
        "u32_loop" => (
            "fn main()->u32{let mut i=0u32;let mut sum=0u32;while i<1000u32{sum=sum+i;i=i+1u32;}return sum;}",
            Value::U32(499500),
        ),
        "u64_loop" => (
            "fn main()->u64{let mut i=0u64;let mut sum=0u64;while i<1000u64{sum=sum+i;i=i+1u64;}return sum;}",
            Value::U64(499500),
        ),
        "f32_loop" => (
            "fn main()->f32{let mut i=0f32;let mut sum=0f32;while i<1000f32{sum=sum+i;i=i+1f32;}return sum;}",
            Value::F32(499500.0),
        ),
        "storage_map" => (
            r#"fn main()->i64{let m=Map<str,i64>().put("one",1).put("two",2);return m.keys().len();}"#,
            Value::I64(2),
        ),
        "map" => (
            r#"fn main()->i64{let m=Map<str,i64>().put("one",1).put("two",2);return m.get("two");}"#,
            Value::I64(2),
        ),
        _ => panic!(),
    };
    let count = args.next().unwrap().parse().unwrap();
    let heap = if args.next().as_deref() == Some("fixed") {
        Storage::Fixed
    } else {
        Storage::Pages(64)
    };
    let m = if input.is_some() {
        tyle_compiler::compile(src.as_bytes())
    } else {
        tyle_compiler::compile_script(src.as_bytes())
    }
    .unwrap();
    let slots = m.slots_for_depth(DEPTH).unwrap();
    Case {
        input,
        m,
        result,
        slots,
        count,
        heap,
        rounds: if count == 1 { 2000 } else { 1 },
    }
}
impl Case {
    pub fn inputs(&self, rt: &mut Runtime) -> Option<[Value; 2]> {
        match self.input.as_ref()? {
            Input::Index => Some([Value::I64(0), Value::I64(5)]),
            Input::Array | Input::Width => Some([Value::I64(320), Value::I64(1200)]),
            Input::Path => Some(["out", "obj"].map(|s| rt.heap.text(s).unwrap())),
            Input::Key => Some(["two", "one"].map(|s| rt.heap.text(s).unwrap())),
        }
    }
    pub fn expected(&self, i: usize) -> Value {
        if self.input.is_some() && i % 2 == 1 {
            match self.input {
                Some(Input::Path) => Value::Bool(false),
                Some(Input::Width) => Value::I64(576),
                Some(Input::Index) => Value::I64(60),
                Some(Input::Array) => Value::I64(1205),
                _ => Value::I64(1),
            }
        } else {
            self.result
        }
    }
    pub fn runtime(&self) -> Runtime<'static> {
        let mut rt = Runtime::new(Limits {
            storage: self.heap,
            objects: 4096,
            ..Limits::default()
        });
        let types = self.m.registry();
        if let Some(t) = types.lookup("CppInfo") {
            let root = rt.heap.text("include").unwrap();
            let p = rt.pack(types, t, 0, &[root]).unwrap();
            rt.provide(types, p).unwrap();
        }
        if self.m.function("inc").is_some() {
            rt.grant("inc", &[Type::I64], Type::I64, 5, |_, args| match args[0] {
                Value::I64(n) => n.checked_add(1).map(Value::I64).ok_or(Trap::Overflow),
                _ => Err(Trap::HostError),
            })
        }
        rt.link(&self.m).unwrap();
        rt
    }
    pub fn measure<'a, V>(
        &self,
        start: Instant,
        instances: &mut [V],
        code: usize,
        runtime: impl Fn(&mut V) -> &mut Runtime<'a>,
        call: impl Fn(&mut V, &[Value]) -> Result<Value, Failure>,
    ) {
        let inputs = instances
            .iter_mut()
            .map(|vm| self.inputs(runtime(vm)))
            .collect::<Vec<_>>();
        let mut run = |i: usize| {
            let mut reserved = 0;
            for (vm, roots) in instances.iter_mut().zip(&inputs) {
                let args = roots
                    .as_ref()
                    .map_or(&[][..], |a| std::slice::from_ref(&a[i % 2]));
                let v = call(vm, args).unwrap();
                assert_eq!(v, self.expected(i));
                let rt = runtime(vm);
                reserved += rt.heap.reserved();
                rt.collect_if_needed(roots.as_ref().map_or(&[][..], |a| a));
            }
            reserved
        };
        let heap = run(0);
        let first = start.elapsed().as_nanos();

        let now = Instant::now();
        for i in 0..self.rounds {
            black_box(run(i));
        }
        let ns = now.elapsed().as_nanos() / self.rounds as u128;
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let peak = status
            .lines()
            .find(|s| s.starts_with("VmHWM:"))
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap();
        println!("{first} {ns} {peak} {heap} {code}");
    }
}
