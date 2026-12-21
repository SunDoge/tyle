mod events {
    include!(concat!(env!("OUT_DIR"), "/events.rs"));
}
use events::callbacks::{
    Callback__i64__to__i64 as Click, Callback__str__to__str as Label, Callback__to__void as Run,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
#[derive(Default)]
struct Editor(Option<Click>);
impl events::Host for Editor {
    fn register(&mut self, key: &str, handler: Click) -> Result<(), String> {
        assert_eq!(key, "click");
        self.0 = Some(handler);
        Ok(())
    }
}
fn main() -> Result<(), events::Error> {
    let count = Rc::new(RefCell::new(1));
    let mut app = Editor::default();
    events::install(&mut app, count.clone())?;
    let click = app.0.take().unwrap();
    assert_eq!(click.call(2)?, 3);
    let mut iso = events::Isolate::default();
    assert_eq!(iso.apply(click.clone(), 4)?, 7);
    assert_eq!(*count.borrow(), 7);
    drop(click);
    assert_eq!(Rc::strong_count(&count), 1);
    let add = iso.adder(3)?;
    assert_eq!(add.call(39)?, 42);
    assert!(add.call(i64::MAX).unwrap_err().message.contains("T007"));
    assert_eq!(add.call_in(&mut iso, 39)?, 42);
    assert_eq!(iso.named()?.call(21)?, 42);
    let twice = Click::new(|x| Ok(x * 2));
    let next = iso.compose(twice)?;
    assert_eq!(next.call(20)?, 41);
    assert_eq!(iso.apply(next, 21)?, 43);
    let bad = Click::new(|_| Err("callback failed".into()));
    assert!(
        iso.apply(bad, 0)
            .unwrap_err()
            .message
            .contains("callback failed")
    );
    let panic = Click::new(|_| panic!("host error"));
    assert!(iso.apply(panic, 0).unwrap_err().message.contains("T015"));
    assert_eq!(iso.apply(add, 1)?, 4);
    let label = iso.label("hello ")?;
    assert_eq!(label.call("世界")?, "hello 世界");
    let rust = Label::new(|x| Ok(format!("a{x}b")));
    assert_eq!(iso.echo(rust)?.call("x\0")?, "ax\0b");
    let invert = events::callbacks::Callback__bool__to__bool::new(|x| Ok(!x));
    assert!(iso.pass(invert)?.call_in(&mut iso, false)?);
    let done = Rc::new(Cell::new(false));
    let flag = done.clone();
    iso.run(Run::new(move || {
        flag.set(true);
        Ok(())
    }))?;
    assert!(done.get());
    Ok(())
}
