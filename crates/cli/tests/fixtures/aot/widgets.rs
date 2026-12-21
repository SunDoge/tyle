mod widgets {
    include!(concat!(env!("OUT_DIR"), "/widgets.rs"));
}
use std::sync::Arc;
use widgets::types::{Draw, Label, Widget};
pub struct Window(i64);
struct App;
impl widgets::Host for App {
    fn window_draw(&mut self, w: Arc<Window>, scale: i64) -> Result<i64, String> {
        if w.0 < 0 {
            return Err("closed".into());
        }
        Ok(w.0 * scale)
    }
    fn window_visible(&mut self, w: Arc<Window>) -> Result<bool, String> {
        Ok(w.0 != 0)
    }
    fn pick(&mut self, a: Widget, b: Widget) -> Result<Widget, String> {
        assert!(matches!(a, Widget::Label(Label { width: 4 })));
        Ok(b)
    }
}
fn main() -> Result<(), widgets::Error> {
    let win = Arc::new(Window(17));
    let native = widgets::native(win.clone())?;
    let label = Widget::Label(Label { width: 4 });
    let mut iso = widgets::Isolate::default();
    let Draw::Window(back) = iso.choose(&mut App, label.clone(), native.clone())? else {
        panic!()
    };
    assert!(Arc::ptr_eq(&back, &win));
    drop(back);
    let hidden = Widget::Window(Arc::new(Window(0)));
    assert_eq!(iso.measure(&mut App, vec![label, native, hidden])?, 42);
    assert_eq!(Arc::strong_count(&win), 1);
    let bad = Arc::new(Window(-1));
    let err = iso
        .measure(&mut App, vec![Widget::Window(bad.clone())])
        .unwrap_err();
    assert!(err.message.contains("closed"));
    assert_eq!(Arc::strong_count(&bad), 1);
    assert_eq!(iso.measure(&mut App, vec![])?, 0);
    Ok(())
}
