mod panel {
    include!(concat!(env!("OUT_DIR"), "/panel.rs"));
}

// This type belongs to the application and can be shared by several scripts.
pub mod model {
    #[derive(Clone, Debug, PartialEq)]
    pub struct Preferences {
        pub theme: String,
        pub font_size: Option<u8>,
    }
}

use model::Preferences as Settings;
use panel::types::Edit;
use std::{
    cell::RefCell,
    future::{Future, poll_fn},
    rc::Rc,
    sync::{Arc, Mutex},
    task::{Context, Poll, Wake, Waker},
    thread,
};

// The application owns the executor. This example waits for an event from
// a worker without spinning. In a GUI, use the application's local executor.
struct WakeThread(thread::Thread);
impl Wake for WakeThread {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn run<T>(f: impl Future<Output = T>) -> T {
    let waker = Waker::from(Arc::new(WakeThread(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut task = std::pin::pin!(f);
    loop {
        match task.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => thread::park(),
        }
    }
}

#[derive(Default)]
struct Editor {
    enabled: bool,
    settings: Option<Settings>,
}

impl panel::Host for Editor {
    fn preview(&mut self, settings: Settings) -> panel::HostFuture<String> {
        // Move the snapshot to a worker. No script heap or Editor borrow escapes.
        let result = Arc::new(Mutex::new((None, None::<Waker>)));
        let mut job = Some(settings);
        Box::pin(poll_fn(move |cx| {
            let mut state = result.lock().unwrap();
            if let Some(label) = state.0.take() {
                return Poll::Ready(Ok(label));
            }
            state.1 = Some(cx.waker().clone());
            if let Some(settings) = job.take() {
                let shared = result.clone();
                thread::spawn(move || {
                    let label = format!(
                        "{} / {}pt",
                        settings.theme,
                        settings.font_size.unwrap_or(14)
                    );
                    let wake = {
                        let mut state = shared.lock().unwrap();
                        state.0 = Some(label);
                        state.1.take()
                    };
                    if let Some(w) = wake {
                        w.wake();
                    }
                });
            }
            Poll::Pending
        }))
    }
    fn persist(&mut self, settings: Settings) -> Result<Result<Settings, String>, String> {
        if settings.font_size.is_some_and(|size| size < 8) {
            return Ok(Err("font too small".into()));
        }
        self.settings = Some(settings.clone());
        Ok(Ok(settings))
    }
    fn lookup(&mut self, key: &str) -> Result<String, String> {
        match key {
            "theme" => Ok("深色".into()),
            _ => Err(format!("unknown setting {key}")),
        }
    }
    fn notify(&mut self, enabled: bool) -> Result<(), String> {
        self.enabled = enabled;
        Ok(())
    }
    fn save(&mut self, data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.to_vec())
    }
}

fn main() {
    let mut editor = Editor::default();
    assert!(
        panel::title(&mut editor, "missing")
            .unwrap_err()
            .message
            .contains("unknown setting")
    );
    assert_eq!(panel::store(&mut editor, &[0, 255]).unwrap(), [0, 255]);
    assert!(editor.enabled);
    assert!(
        panel::scale(1, 0)
            .unwrap_err()
            .message
            .contains("DivisionByZero")
    );
    assert_eq!(panel::scale(84, 2).unwrap(), 42);
    let loaded = panel::load_settings(r#"{"fontSize":16}"#).unwrap().unwrap();
    assert_eq!(loaded.theme, "system");
    assert_eq!(
        panel::save_settings(loaded).unwrap().unwrap(),
        r#"{"theme":"system","fontSize":16}"#
    );
    assert!(panel::load_settings(r#"{"theme":"  "}"#).unwrap().is_err());
    let reset = panel::update(&mut editor, Edit::Reset).unwrap().unwrap();
    assert_eq!(reset.theme, "system");
    let current = Rc::new(RefCell::new(reset.clone()));
    let on_apply = panel::on_apply(current.clone()).unwrap();
    let edit = Edit::Apply(Settings {
        theme: "night".into(),
        font_size: Some(4),
    });
    assert_eq!(
        on_apply.call(&mut editor, edit).unwrap(),
        Err("font too small".into())
    );
    assert_eq!(editor.settings, Some(reset.clone()));
    assert_eq!(*current.borrow(), reset);
    let mut isolate = panel::Isolate::default();
    let valid = Edit::Apply(Settings {
        theme: "night".into(),
        font_size: Some(16),
    });
    on_apply
        .call_in(&mut isolate, &mut editor, valid)
        .unwrap()
        .unwrap();
    assert_eq!(current.borrow().theme, "night");
    assert_eq!(Some(current.borrow().clone()), editor.settings);
    assert_eq!(
        run(isolate.preview_label(&mut editor, reset)).unwrap(),
        "Preview: system / 14pt"
    );
    assert_eq!(isolate.scale(84, 2).unwrap(), 42);
    println!("{}", panel::title(&mut editor, "theme").unwrap());
}
