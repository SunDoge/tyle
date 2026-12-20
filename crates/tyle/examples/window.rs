//! Run with cargo run -p tyle --example window
use std::sync::Arc;
use tyle::{Host, Tyle};

#[derive(Tyle)]
#[tyle(opaque)]
struct Window {
    width: i64,
    height: i64,
}

#[tyle::export]
impl Window {
    /// Width in logical pixels.
    pub fn width(&self) -> i64 {
        self.width
    }

    pub fn height(&self) -> i64 {
        self.height
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = Host::new().export(Window::binding(1));
    if std::env::args().nth(1).as_deref() == Some("--sdk") {
        print!("{}", host.sdk()?);
        return Ok(());
    }
    let mut app = host.load(
        r#"
        impl Window {
            fn area(self) -> i64 { self.width() * self.height() }
        }
        pub fn measure(w: Window) -> i64 { w.area() }
        "#,
    )?;
    let window = Arc::new(Window {
        width: 800,
        height: 600,
    });
    let area = app.call::<i64>("measure", (window,))?;
    assert_eq!(area, 480_000);
    println!("{area}");
    Ok(())
}
