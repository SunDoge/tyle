#![cfg(feature = "compiler")]
use std::{
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};
use tyle::{Host, Trap, Tyle};

#[derive(Default)]
struct Gate {
    polls: usize,
    value: Option<i64>,
    waker: Option<Waker>,
}
#[derive(Default, Tyle)]
#[tyle(opaque)]
struct Service(Mutex<[Gate; 2]>);
impl Service {
    fn finish(&self, index: usize, value: i64) {
        let mut gates = self.0.lock().unwrap();
        let gate = &mut gates[index];
        gate.value = Some(value);
        let wake = gate.waker.take().unwrap();
        drop(gates);
        wake.wake();
    }
}
#[tyle::export]
impl Service {
    pub async fn fetch(&self, index: i64) -> i64 {
        std::future::poll_fn(|cx| {
            let mut gates = self.0.lock().unwrap();
            let gate = &mut gates[index as usize];
            gate.polls += 1;
            if let Some(value) = gate.value.take() {
                return Poll::Ready(value);
            }
            gate.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}
const SOURCE: &str = r#"
struct Page { service:Service, count:i64=0 }
impl Page {
    pub fn load(&mut self,index:i64,label:str)->str {
        let title=label+"!";
        let result=self.service.fetch(index);
        self.count+=result;
        title
    }
    #[no_suspend] pub fn view(&self)->i64{ self.count }
    pub fn bump(&mut self) {self.count+=1;}
    pub fn group(&mut self){spawn self.child();}
    fn child(&mut self){self.count=self.service.fetch(0);}
}
pub fn create(service:Service)->&mut Page{let mut p=Page{service:service};&mut p}
pub fn spin()->i64{let mut i=0;while i<100{i+=1;}i}
pub fn text(s:str)->str{s+"!"}
"#;

#[test]
fn view_while_loading_and_out_of_order_completion() {
    let service = Arc::new(Service::default());
    let mut workspace = Host::new()
        .export(Service::binding(1))
        .load(SOURCE)
        .unwrap();
    let mut session = workspace.session().unwrap();
    let page = session
        .instantiate("create", (service.clone(),), 5000)
        .unwrap();
    let load = page.method::<(i64, String), String>("load").unwrap();
    let view = page.method::<(), i64>("view").unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let a = session.spawn(&load, (0, "first".into()), 5000).unwrap();
    let b = session.spawn(&load, (1, "second".into()), 5000).unwrap();
    session.collect();
    assert_eq!(session.poll_tasks(&mut cx, 1000), 0);
    assert_eq!(view.call(&mut session, (), 5000).unwrap(), 0);
    session.gc_step(32);
    session.collect();
    // An idle render loop does not poll sleeping futures. Wake from
    // another thread and verify that the new host context gets notified.
    #[derive(Default)]
    struct Counter(std::sync::atomic::AtomicUsize);
    impl std::task::Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let count = Arc::new(Counter::default());
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let before = service.0.lock().unwrap()[1].polls;
    for _ in 0..20 {
        assert_eq!(session.poll_tasks(&mut cx, 1), 0);
    }
    assert_eq!(service.0.lock().unwrap()[1].polls, before);
    assert_eq!(count.0.load(std::sync::atomic::Ordering::Relaxed), 0);
    let worker = service.clone();
    std::thread::spawn(move || worker.finish(1, 20))
        .join()
        .unwrap();
    assert_eq!(count.0.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert!(session.poll_task(&a, &mut cx, 1000).is_pending());
    assert!(!b.is_finished());
    assert_eq!(session.poll_tasks(&mut cx, 1000), 1);
    assert_eq!(view.call(&mut session, (), 5000).unwrap(), 20);
    page.method::<(), ()>("bump")
        .unwrap()
        .call(&mut session, (), 5000)
        .unwrap();
    session.collect();
    service.finish(0, 21);
    assert_eq!(
        session.poll_task(&a, &mut cx, 1000),
        Poll::Ready(Ok("first!".into()))
    );
    session.collect();
    assert_eq!(session.task_result(&b), Poll::Ready(Ok("second!".into())));
    assert_eq!(view.call(&mut session, (), 5000).unwrap(), 42);
    assert!(!session.cancel(&a));
}

#[test]
fn cancel_one_group_then_drop_session() {
    let service = Arc::new(Service::default());
    let mut workspace = Host::new()
        .export(Service::binding(1))
        .load(SOURCE)
        .unwrap();
    let mut session = workspace.session().unwrap();
    let page = session
        .instantiate("create", (service.clone(),), 5000)
        .unwrap();
    let group = page.method::<(), ()>("group").unwrap();
    let load = page.method::<(i64, String), String>("load").unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let a = session.spawn(&group, (), 5000).unwrap();
    let b = session.spawn(&load, (1, "second".into()), 5000).unwrap();
    assert_eq!(session.poll_tasks(&mut cx, 1000), 0);
    let refs = Arc::strong_count(&service);
    assert!(session.cancel(&a));
    assert_eq!(Arc::strong_count(&service), refs - 1);
    assert!(matches!(session.task_result(&a),Poll::Ready(Err(e)) if e.trap==Trap::Cancelled));
    service.finish(1, 42);
    assert_eq!(session.poll_tasks(&mut cx, 1000), 1);
    assert_eq!(session.task_result(&b), Poll::Ready(Ok("second!".into())));
    let c = session.spawn(&group, (), 5000).unwrap();
    session.poll_tasks(&mut cx, 1000);
    drop(session);
    assert!(c.is_finished());
    assert_eq!(Arc::strong_count(&service), 1);
    let mut next = workspace.session().unwrap();
    assert!(
        matches!(next.poll_task(&b,&mut cx,10),Poll::Ready(Err(e)) if e.trap==Trap::InvalidHandle)
    );
}

#[test]
fn fuel_and_fair_slices() {
    let mut workspace = Host::new()
        .task_limit(2)
        .export(Service::binding(1))
        .load(SOURCE)
        .unwrap();
    let mut session = workspace.session().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let a = session.spawn_function::<i64>("spin", (), 8).unwrap();
    let b = session
        .spawn_function::<String>("text", ("owned".to_owned(),), 5000)
        .unwrap();
    assert!(
        matches!(session.spawn_function::<i64>("spin",(),50),Err(e) if e.trap==Trap::TaskLimit)
    );
    for _ in 0..64 {
        session.poll_tasks(&mut cx, 1);
        session.collect();
        if a.is_finished() && b.is_finished() {
            break;
        }
    }
    assert!(matches!(session.task_result(&a),Poll::Ready(Err(e)) if e.trap==Trap::OutOfFuel));
    assert_eq!(session.task_result(&b), Poll::Ready(Ok("owned!".into())));
    let c = session.spawn_function::<i64>("spin", (), 5000).unwrap();
    assert!(session.poll_task(&c, &mut cx, 1).is_pending());
    assert_eq!(session.poll_task(&c, &mut cx, 4000), Poll::Ready(Ok(100)));
}

#[test]
fn full_queue_survives_repeated_suspension() {
    let mut space = Host::new()
        .task_limit(32)
        .load("pub fn f(s:str)->str{yield;yield;s}")
        .unwrap();
    let mut session = space.session().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let all: Vec<_> = (0..32)
        .map(|i| {
            session
                .spawn_function::<String>("f", (i.to_string(),), 1000)
                .unwrap()
        })
        .collect();
    for _ in 0..10 {
        session.poll_tasks(&mut cx, 32);
        session.collect();
    }
    for (i, t) in all.iter().enumerate() {
        assert_eq!(session.task_result(t), Poll::Ready(Ok(i.to_string())));
    }
}
