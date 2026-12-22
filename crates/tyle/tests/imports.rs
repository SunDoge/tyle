#![cfg(feature = "compiler")]
use tyle::{Host, Module, Trap, Tyle};

#[derive(Tyle, Debug, PartialEq)]
struct Card {
    title: String,
}

#[tyle::import]
trait Panel {
    fn cards(card: Card) -> Vec<Card>;
    fn add(left: i64, right: i64) -> i64;
    fn reset();
}

#[test]
fn generated_sdk_and_owned_results() {
    let sdk = Host::new().imports::<Panel>().sdk().unwrap();
    assert_eq!(sdk.matches("struct Card").count(), 1);
    let source = format!(
        r#"
        pub fn cards(card: Card) -> Vec<Card> {{ return [card]; }}
        pub fn add(left: i64, right: i64) -> i64 {{ return left + right; }}
        pub fn reset() {{}}
        {sdk}"#
    );
    let module = Module::compile(source).unwrap();
    #[cfg(feature = "bytecode")]
    let module = Module::from_bytecode(&module.to_bytecode().unwrap()).unwrap();
    let api = Panel::new(&module).unwrap();
    drop(module);
    let card = || Card {
        title: "密码库".into(),
    };
    let owned = api.cards(card()).unwrap();
    api.reset().unwrap();
    assert_eq!(api.add(2, 3).unwrap(), 5);
    assert_eq!(owned, [card()]);
}

#[test]
fn binding_checks_every_entry_before_execution() {
    #[tyle::import]
    trait Api {
        fn first() -> i64;
        fn second(x: i64) -> i64;
    }
    for (decl, expected) in [
        ("", Trap::UnknownFunction),
        ("fn second(x:i64)->i64{return x;}", Trap::PermissionDenied),
        ("pub fn second()->i64{return 1;}", Trap::SignatureMismatch),
        (
            "pub fn second(x:i64)->bool{return true;}",
            Trap::SignatureMismatch,
        ),
    ] {
        let module = Module::compile(format!("pub fn first()->i64{{return 1;}} {decl}")).unwrap();
        let error = Api::new(&module).err().unwrap();
        assert_eq!(error.name, "second");
        assert_eq!(error.source, expected);
    }
}

#[test]
fn per_entry_limits_and_fresh_invocations() {
    #[tyle::import(fuel = 1)]
    trait Budget {
        fn limited(x: i64) -> i64;
        #[tyle(depth = 1, fuel = 100)]
        fn shallow(x: i64) -> i64;
        #[tyle(depth = 8, fuel = 100)]
        fn ok(x: i64) -> i64;
    }
    let api = Budget::new(
        &Module::compile(
            "
        pub fn limited(x:i64)->i64{return x+1;}
        pub fn shallow(x:i64)->i64{return ok(x) + 1;}
        pub fn ok(x:i64)->i64{return x+1;}
    ",
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(api.limited(2).unwrap_err().trap, Trap::OutOfFuel);
    assert_eq!(api.shallow(2).unwrap_err().trap, Trap::StackLimit);
    assert_eq!(api.ok(2).unwrap(), 3);
    assert_eq!(api.ok(i64::MAX).unwrap_err().trap, Trap::Overflow);
    assert_eq!(api.ok(0).unwrap(), 1);
}
