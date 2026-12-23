mod state {
    include!(concat!(env!("OUT_DIR"), "/state.rs"));
}
use state::types::State;
use std::{cell::RefCell, rc::Rc};
struct Host;
impl state::Host for Host {
    fn wait_for_edit(&mut self, cell: Rc<RefCell<i64>>) -> state::HostFuture<i64> {
        Box::pin(async move {
            *cell.borrow_mut() = 106;
            std::future::pending().await
        })
    }
    fn revise(&mut self, x: Rc<RefCell<i64>>) -> Result<Rc<RefCell<i64>>, String> {
        assert_eq!(*x.borrow(), 42);
        *x.borrow_mut() = 99;
        Ok(x)
    }
}
fn main() -> Result<(), state::Error> {
    let mut iso = state::Isolate::default();
    assert_eq!(iso.revise_local(&mut Host)?, 100);
    let c = iso.fresh(0)?;
    let out = iso.update(&mut Host, c.clone(), c.clone())?;
    assert!(Rc::ptr_eq(&c, &out));
    assert_eq!(*c.borrow(), 100);
    drop(out);
    assert_eq!(Rc::strong_count(&c), 1);
    {
        let _guard = c.borrow_mut();
        assert!(iso.read(c.clone()).unwrap_err().message.contains("borrow"));
        assert!(
            iso.write(c.clone(), 4)
                .unwrap_err()
                .message
                .contains("borrow")
        );
    }
    assert_eq!(iso.read(c.clone())?, 100);
    assert!(iso.fail(c.clone()).unwrap_err().message.contains("T006"));
    assert_eq!(*c.borrow(), 9);
    assert_eq!(Rc::strong_count(&c), 1);
    {
        use std::task::{Context, Waker};
        let mut host = Host;
        let mut pending = std::pin::pin!(iso.watch(&mut host, c.clone()));
        assert!(
            pending
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(*c.borrow(), 106);
    }
    assert_eq!(Rc::strong_count(&c), 1);
    let huge = Rc::new(RefCell::new(vec![99; 1_000_000]));
    assert!(iso.scan(huge.clone()).unwrap_err().message.contains("T001"));
    assert_eq!(huge.borrow().len(), 1_000_000);
    let xs = Rc::new(RefCell::new(vec![2, 3, 2]));
    assert_eq!(iso.track(xs.clone())?, [2, 3, 2]);
    assert_eq!(*xs.borrow(), [3, 2, 5, 9]);
    let s = Rc::new(RefCell::new(State {
        name: "old".into(),
        flags: vec![true, false],
    }));
    assert_eq!(iso.rename(s.clone(), "新")?.name, "old");
    assert_eq!(s.borrow().name, "新");
    assert_eq!(s.borrow().flags, [true, false]);
    Ok(())
}
