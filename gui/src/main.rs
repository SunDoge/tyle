use plico_tree::prelude::*;
use tyle::{
    Closure, Module, Persistent, Runtime, Tyle, Vm,
    vm::{Frame, Slot},
};

const PLUGIN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/plugin/settings.tyl");
const PERMISSIONS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/plugin/permissions.tyl");
const INITIAL: &str = r#"{"volume":45,"muted":false}"#;
const FUEL: u64 = 50_000;
type Handler = Closure<(), Result<String, String>>;

#[derive(Tyle)]
struct Action {
    title: String,
    click: Handler,
}
#[derive(Tyle)]
struct Panel {
    heading: String,
    readout: String,
    actions: Vec<Action>,
}
struct Mounted {
    heading: String,
    readout: String,
    buttons: Vec<(String, Persistent<Handler>)>,
}
impl Mounted {
    fn render(module: &Module, vm: &mut Vm, config: &str) -> Result<Self, String> {
        let settings = module
            .function::<(&str,), Result<Panel, String>>("settings")
            .map_err(|e| e.to_string())?;
        let panel = settings
            .call(vm, (config,), FUEL)
            .map_err(|e| e.to_string())??;
        if panel.actions.len() > 16 {
            return Err("Too many actions".into());
        }
        let mut buttons = Vec::new();
        for a in panel.actions {
            buttons.push((a.title, vm.persist(a.click).map_err(|e| e.to_string())?));
        }
        Ok(Self {
            heading: panel.heading,
            readout: panel.readout,
            buttons,
        })
    }
}

struct Application {
    permissions: bool,
    module: Module,
    slots: Vec<Slot>,
    frames: [Frame; 32],
    runtime: Runtime<'static>,
    config: String,
    panel: Mounted,
    status: String,
}
impl Application {
    fn load(source: &str, config: &str) -> Result<Self, String> {
        let module = Module::compile(source).map_err(|e| e.to_string())?;
        let count = module.slots_for_depth(32).ok_or("workspace overflow")?;
        let mut slots = vec![Slot::default(); count];
        let mut frames = [Frame::default(); 32];
        let mut vm = Vm::new(&module, &mut slots, &mut frames);
        vm.set_auto_gc(true);
        let panel = Mounted::render(&module, &mut vm, config)?;
        let runtime = vm.runtime;
        Ok(Self {
            permissions: false,
            module,
            slots,
            frames,
            runtime,
            config: config.into(),
            panel,
            status: String::new(),
        })
    }
    fn permission_tool(source: &str, config: &str) -> Result<Self, String> {
        let mut app = Self::load(source, config)?;
        app.permissions = true;
        Ok(app)
    }
    fn reload(&mut self, source: &str) -> Result<(), String> {
        *self = if self.permissions {
            Self::permission_tool(source, &self.config)?
        } else {
            Self::load(source, &self.config)?
        };
        Ok(())
    }
    fn click(&mut self, index: usize) -> Result<(), String> {
        let mut vm = Vm::with_runtime(
            &self.module,
            &mut self.slots,
            &mut self.frames,
            std::mem::take(&mut self.runtime),
        );
        vm.set_auto_gc(true);
        let result = (|| {
            let next = self.panel.buttons[index]
                .1
                .call(&mut vm, (), FUEL)
                .map_err(|e| e.to_string())??;
            // Install the next generation only after all handlers have been rooted.
            self.panel = Mounted::render(&self.module, &mut vm, &next)?;
            self.config = next;
            Ok(())
        })();
        self.runtime = vm.runtime;
        self.runtime.collect_if_needed(&[]);
        result
    }
}
impl TreeView for Application {
    #[component]
    fn show(&mut self, ui: &mut Ui<'_>) {
        column()
            .size_full()
            .padding(28.)
            .gap(18.)
            .background(Color::Literal(0xf3f5f9))
            .show(ui, |ui| {
                row()
                    .width_full()
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .show(ui, |ui| {
                        text(if self.permissions {
                            "Unix permissions"
                        } else {
                            "Sound settings"
                        })
                        .weight(650)
                        .font_size(22.)
                        .show(ui);
                        if button("Reload script").ghost().show(ui).clicked() {
                            self.status = match std::fs::read_to_string(if self.permissions {
                                PERMISSIONS
                            } else {
                                PLUGIN
                            })
                            .map_err(|e| e.to_string())
                            .and_then(|s| self.reload(&s))
                            {
                                Ok(()) => "Script reloaded".into(),
                                Err(e) => e,
                            };
                        }
                    });
                column()
                    .width_full()
                    .padding(22.)
                    .gap(14.)
                    .radius(16.)
                    .background(Color::Panel)
                    .border(1., Color::Border)
                    .show(ui, |ui| {
                        text(self.panel.heading.as_str())
                            .font_size(if self.permissions { 22. } else { 16. })
                            .weight(550)
                            .show(ui);
                        text(self.panel.readout.as_str())
                            .font_size(42.)
                            .weight(650)
                            .color(Color::Literal(0x354fc9))
                            .show(ui);
                        let mut selected = None;
                        let labels = ["Owner", "Group", "Others", "Presets"];
                        for (group, buttons) in self.panel.buttons.chunks(3).enumerate() {
                            row()
                                .key(group)
                                .gap(10.)
                                .align(Align::Center)
                                .show(ui, |ui| {
                                    if self.permissions {
                                        row().width(78.).show(ui, |ui| {
                                            text(labels.get(group).copied().unwrap_or(""))
                                                .weight(550)
                                                .show(ui);
                                        });
                                    }
                                    for (column, (label, _)) in buttons.iter().enumerate() {
                                        let index = group * 3 + column;
                                        let control = button(label.as_str())
                                            .key(index)
                                            .size(if self.permissions { 130. } else { 100. }, 36.);
                                        let control = if self.permissions
                                            && (group >= 3 || label.ends_with("Off"))
                                        {
                                            control.ghost()
                                        } else {
                                            control
                                        };
                                        if control.show(ui).clicked() {
                                            selected = Some(index);
                                        }
                                    }
                                });
                        }
                        if let Some(i) = selected {
                            self.status = self.click(i).err().unwrap_or_default();
                        }
                    });
                if self.permissions {
                    text("Preview only. No files are changed.")
                        .font_size(14.)
                        .show(ui);
                }
                if !self.status.is_empty() {
                    text(self.status.as_str()).show(ui);
                }
            });
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let permissions = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("--permissions") => true,
        _ => return Err("usage: tyle-gui [--permissions]".into()),
    };
    let app = if permissions {
        Application::permission_tool(&std::fs::read_to_string(PERMISSIONS)?, "420")?
    } else {
        Application::load(&std::fs::read_to_string(PLUGIN)?, INITIAL)?
    };
    plico_desktop::run_source(
        TreeSource::new(app),
        plico_desktop::WindowOptions::new()
            .title("Tyle · Plico")
            .initial_inner_size(
                if permissions { 630 } else { 520 },
                if permissions { 510 } else { 350 },
            ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plico_tree::TreeTester;
    const SOURCE: &str = include_str!("../plugin/settings.tyl");
    #[test]
    fn replaced_buttons_release_old_captures() {
        let mut app = Application::load(SOURCE, INITIAL).unwrap();
        let old = app.panel.buttons[0].1.downgrade();
        app.click(1).unwrap();
        app.runtime.collect(&[]);
        let vm = Vm::with_runtime(&app.module, &mut app.slots, &mut app.frames, app.runtime);
        assert!(old.get(&vm).is_none());
        assert!(app.panel.buttons[0].1.downgrade().get(&vm).is_some());
    }
    #[test]
    fn click_reload_and_recover() {
        let mut t = TreeTester::new(Application::load(SOURCE, INITIAL).unwrap());
        assert!(t.has_text("45%"));
        t.view_mut().runtime.collect(&[]);
        t.click_button("Raise");
        t.frame();
        assert!(t.has_text("50%"));
        t.click_button("Mute");
        t.frame();
        assert!(t.has_text("Muted"));
        t.click_button("Unmute");
        t.frame();
        assert!(t.has_text("50%"));
        assert!(t.view_mut().reload("fn broken(").is_err());
        t.click_button("Lower");
        t.frame();
        assert!(t.has_text("45%"));
        t.view_mut()
            .reload(&SOURCE.replace("level + 5", "level / 0"))
            .unwrap();
        t.frame();
        t.click_button("Raise");
        t.frame();
        assert!(t.view().status.contains("DivisionByZero"));
        assert!(t.has_text("45%"));
        t.click_button("Lower");
        t.frame();
        assert!(t.has_text("40%"));
        t.view_mut()
            .reload(&SOURCE.replace("level + 5", "level + 10"))
            .unwrap();
        t.frame();
        t.click_button("Raise");
        t.frame();
        assert!(t.has_text("50%"));
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;
    use plico_tree::TreeTester;
    const SOURCE: &str = include_str!("../plugin/permissions.tyl");
    #[test]
    fn presets_and_bits() {
        let mut ui = TreeTester::new(Application::permission_tool(SOURCE, "420").unwrap());
        assert!(ui.has_text("644") && ui.has_text("rw-r--r--"));
        ui.click_button("Directory 755");
        ui.frame();
        assert!(ui.has_text("755") && ui.has_text("rwxr-xr-x"));
        ui.click_button("Private 600");
        ui.frame();
        assert!(ui.has_text("600"));
        ui.click_button("Write   On");
        ui.frame();
        assert!(ui.has_text("400") && ui.has_text("r--------"));
        ui.view_mut().reload(SOURCE).unwrap();
        ui.frame();
        assert_eq!(ui.view().panel.readout, "400");
        assert!(Application::permission_tool(SOURCE, "512").is_err());
    }
    #[test]
    fn every_mask_matches_octal() {
        let mut app = Application::permission_tool(SOURCE, "0").unwrap();
        for n in 0..512 {
            // Gray code visits each mask through a single toggle.
            if n > 0 {
                app.click(8 - (n as u32).trailing_zeros() as usize).unwrap();
            }
            let mask = n ^ (n >> 1);
            assert_eq!(app.panel.readout, format!("{mask:03o}"));
            let symbolic: String = "rwxrwxrwx"
                .chars()
                .enumerate()
                .map(|(i, c)| if mask & (256 >> i) == 0 { '-' } else { c })
                .collect();
            assert_eq!(app.panel.heading, symbolic);
        }
    }
}
