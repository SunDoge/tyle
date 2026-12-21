mod rule {
    include!(concat!(env!("OUT_DIR"), "/rule.rs"));
}

fn main() -> Result<(), rule::Error> {
    let mut isolate = rule::Isolate::default();
    let mut actions = Vec::new();
    let mut providers = rule::Providers::default();
    assert_eq!(
        isolate.build(&providers, &mut actions)?,
        Err("provider absent".into())
    );
    assert!(actions.is_empty());

    providers.cpp_info = Some(rule::types::CppInfo {
        include: "sdk/include".into(),
    });
    assert_eq!(isolate.build(&providers, &mut actions)?, Ok(true));
    for action in actions {
        println!("{} {}", action.name, action.input);
    }
    Ok(())
}
