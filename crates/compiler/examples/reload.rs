//! Run from the workspace root with cargo run -p tyle-compiler --example reload.
use tyle_compiler::reload::{LiveModule, ReloadError, Workspace};
use tyle_vm::{Frame, Runtime, Slot, Trap, VerifiedModule};

fn closed(_: &VerifiedModule) -> Result<Runtime<'static>, Trap> {
    Ok(Runtime::default())
}

fn show(app: &LiveModule) -> Result<(), ReloadError> {
    let heap = &app.runtime().heap;
    let fields = heap.values(app.state())?;
    let schema = app
        .module()
        .registry()
        .variant(app.state().ty(), 0)
        .unwrap();
    print!("v{}", app.version());
    for (index, (name, _)) in schema.fields.iter().enumerate() {
        let (offset, _) = app
            .module()
            .registry()
            .field(app.state().ty(), 0, index)
            .unwrap();
        let value = fields[offset];
        if let Ok(text) = heap.as_str(value) {
            print!(" {name}={text}");
        } else {
            print!(" {name}={value:?}");
        }
    }
    println!();
    Ok(())
}

fn main() -> Result<(), ReloadError> {
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 8];
    let mut workspace = Workspace {
        slots: &mut slots,
        frames: &mut frames,
        fuel: 10000,
    };
    let mut app = LiveModule::load(
        include_bytes!("../../../examples/reload/v1.tyl"),
        closed,
        &mut workspace,
    )?;
    app.call("click", &[], &mut workspace)?;
    show(&app)?;
    app.reload(
        include_bytes!("../../../examples/reload/v2.tyl"),
        closed,
        &mut workspace,
    )?;
    app.call("click", &[], &mut workspace)?;
    show(&app)
}
