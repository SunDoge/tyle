mod net;

use std::{
    cell::Cell,
    future::{Future, poll_fn},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

#[derive(Default)]
struct Counter(AtomicUsize);
impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

struct Watch(Rc<Cell<usize>>);
impl Drop for Watch {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

#[derive(Default)]
struct Host {
    log: Rc<Cell<i64>>,
    jobs: Rc<Cell<usize>>,
}
impl Host {
    fn watch(&self) -> Watch {
        self.jobs.set(self.jobs.get() + 1);
        Watch(self.jobs.clone())
    }
}

impl net::Host for Host {
    fn release(&mut self, id: i64) -> Result<(), String> {
        self.log(id)?;
        if id == 9 {
            Err("release failed".into())
        } else {
            Ok(())
        }
    }
    fn log(&mut self, n: i64) -> Result<(), String> {
        self.log.set(self.log.get() * 10 + n);
        Ok(())
    }
    fn tick(&mut self, n: i64) -> net::HostFuture<i64> {
        let watch = self.watch();
        let mut first = n != 1;
        Box::pin(poll_fn(move |cx| {
            let _keep = &watch;
            if first {
                first = false;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            Poll::Ready(Ok(n))
        }))
    }
    fn get(&mut self, key: String) -> net::HostFuture<String> {
        let watch = self.watch();
        let mut first = true;
        Box::pin(poll_fn(move |cx| {
            let _keep = &watch;
            if first {
                first = false;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            match key.as_str() {
                "bad" => Poll::Ready(Err("failed".into())),
                "panic" => panic!("host panic"),
                _ => Poll::Ready(Ok(key.clone())),
            }
        }))
    }
}

fn run<T>(f: impl Future<Output = T>) -> T {
    let wakes = Arc::new(Counter::default());
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(f);
    for _ in 0..10 {
        if let Poll::Ready(result) = future.as_mut().poll(&mut cx) {
            return result;
        }
        assert_ne!(wakes.0.swap(0, Ordering::Relaxed), 0);
    }
    panic!("did not complete")
}

fn main() {
    let mut host = Host::default();
    let mut isolate = net::Isolate::default();
    let jobs = host.jobs.clone();
    let log = host.log.clone();
    {
        let mut f = std::pin::pin!(isolate.fetch(&mut host, "cancel"));
        assert!(
            f.as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(log.get(), 1);
        assert_eq!(jobs.get(), 2);
    }
    assert_eq!(jobs.get(), 0);
    log.set(0);
    assert_eq!(run(isolate.fetch(&mut host, "世界")).unwrap(), "hi 世界");
    assert_eq!(log.get(), 132);
    assert_eq!(run(net::race(&mut host)).unwrap(), 6);
    assert_eq!(run(net::fallback(&mut host)).unwrap(), 42);
    assert_eq!(run(net::rotate(&mut host)).unwrap(), 1212);
    assert!(
        run(isolate.reused(&mut host))
            .unwrap_err()
            .message
            .contains("T011")
    );
    for key in ["bad", "panic"] {
        let err = run(isolate.fetch(&mut host, key)).unwrap_err();
        assert!(err.message.contains("T015") && err.offset > 0);
        assert_eq!(jobs.get(), 0);
    }
    assert!(
        run(isolate.trap(&mut host))
            .unwrap_err()
            .message
            .contains("T006")
    );
    assert_eq!(jobs.get(), 0);
    log.set(0);
    assert_eq!(run(isolate.parent(&mut host)).unwrap(), "parent");
    assert_eq!(log.get(), 12);
    assert_eq!(jobs.get(), 0);

    log.set(0);
    {
        let mut f = std::pin::pin!(isolate.cleanup(&mut host, 2));
        assert!(
            f.as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(log.get(), 0);
    }
    assert_eq!(log.get(), 21);
    assert_eq!(jobs.get(), 0);
    log.set(0);
    assert!(
        run(isolate.cleanup(&mut host, 9))
            .unwrap_err()
            .message
            .contains("release failed")
    );
    assert_eq!(log.get(), 91);
    log.set(0);
    assert!(
        isolate
            .cleanup_error(&mut host)
            .unwrap_err()
            .message
            .contains("T006")
    );
    assert_eq!(log.get(), 91);
    log.set(0);
    assert!(
        isolate
            .depth(&mut host, 16)
            .unwrap_err()
            .message
            .contains("T019")
    );
    assert_eq!(log.get(), 1111111111111111);
    log.set(0);
    assert_eq!(run(isolate.group(&mut host)).unwrap(), 42);
    assert_eq!(log.get(), 122);
    log.set(0);
    assert_eq!(run(isolate.cleanup(&mut host, 3)).unwrap(), "done");
    assert_eq!(log.get(), 31);

    let inputs = net::Providers { i64: Some(5) };
    let mut actions = vec![];
    {
        let mut future = std::pin::pin!(isolate.plan(&mut host, &inputs, &mut actions));
        assert!(
            future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
    }
    assert_eq!(jobs.get(), 0);
    assert!(actions.is_empty());
    assert_eq!(
        run(isolate.plan(&mut host, &inputs, &mut actions)).unwrap(),
        Ok(5)
    );
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].name, "fetch");
    let handler = isolate.delayed(2).unwrap();
    {
        let mut future = std::pin::pin!(handler.call_in(&mut isolate, &mut host, 40));
        assert!(
            future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(jobs.get(), 1);
    }
    assert_eq!(jobs.get(), 0);
    assert_eq!(
        run(handler.call_in(&mut isolate, &mut host, 40)).unwrap(),
        42
    );
    assert_eq!(run(handler.call(&mut host, 40)).unwrap(), 42);
}
