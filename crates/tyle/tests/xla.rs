#![cfg(feature = "jit-xla")]
use tyle::{Host, Trap, extension::Compiler, jit::xla::Xla};

const SGD: &str = include_str!("../../../experiments/xla/sgd.tyl");

fn compiler(lanes: usize) -> Compiler {
    let mut c = Compiler::default();
    c.register(Xla { lanes }).unwrap();
    c
}

#[test]
fn attribute_is_local_and_batch_matches_scalar_cost() {
    assert!(Host::new().compile(SGD).is_err());
    let (script, artifacts) = Host::new().compile_with(&compiler(4), SGD).unwrap();
    let (_, direct) = compiler(4).compile_ir(SGD).unwrap();
    let k = artifacts.get::<Xla>("update").unwrap();
    let ir = k.stablehlo();
    assert_eq!(direct.get::<Xla>("update").unwrap().stablehlo(), ir);
    assert!(
        ir.contains("tensor<4xf32>")
            && ir.contains("stablehlo.multiply")
            && ir.contains("stablehlo.subtract")
    );
    let a = &[1.0; 4];
    assert_eq!(k.check(&[a, a], k.fuel()), Ok(()));
    assert_eq!(k.check(&[a, a], k.fuel() - 1), Err(Trap::OutOfFuel));
    assert_eq!(k.check(&[a], k.fuel()), Err(Trap::SignatureMismatch));
    assert_eq!(
        k.check(&[a, &a[..3]], k.fuel()),
        Err(Trap::SignatureMismatch)
    );
    let fuel = k.fuel() / 4;
    assert_eq!(
        script.call::<f32>("update", (1f32, 2f32), fuel).unwrap(),
        0.75
    );
    assert_eq!(
        script
            .call::<f32>("update", (1f32, 2f32), fuel - 1)
            .unwrap_err()
            .trap,
        Trap::OutOfFuel
    );
}

#[test]
fn reject_unsupported_graphs_before_dispatch() {
    for (n, src) in [
        (0, SGD),
        (usize::MAX, SGD),
        (1, "#[elementwise] pub fn f(x:i64)->i64{x}"),
        (
            1,
            "#[elementwise] pub fn f(x:f32)->f32{if x<0.0f32{return -x;} x}",
        ),
        (
            1,
            "fn g(x:f32)->f32{x} #[elementwise] pub fn f(x:f32)->f32{g(x)}",
        ),
        (1, "#[elementwise] fn f(x:f32)->f32{x} pub fn main(){}"),
    ] {
        let err = compiler(n).compile(src).err().unwrap();
        assert_eq!(err.code, "XLA01", "{src}: {err:?}");
    }
}
