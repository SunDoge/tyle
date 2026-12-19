pub mod panel;
use panel::{Event, Panel};
use plico_tree::prelude::*;
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use tyle::{
    Host, Script, Tyle, Vm,
    vm::{Frame, Slot},
};

type Error = Box<dyn std::error::Error>;
#[derive(Debug, Clone, PartialEq, Tyle)]
struct Prefs {
    size: i64,
    numbers: bool,
    wrap: bool,
}
#[derive(Debug, Clone, Tyle)]
struct Editor {
    draft: Prefs,
    saved: Prefs,
}

const CODEC: &str = r#"
pub fn decode(data:str)->Option<Prefs> {
    match json::decode(Prefs,data) {
        .Ok(p) => Option<Prefs>::Some(p),
        .Err(_) => Option<Prefs>::None,
    }
}
pub fn encode(p:Prefs)->str { json::encode(p).unwrap_or("") }
"#;
struct Settings {
    panel: Panel<Editor>,
    path: PathBuf,
    codec: Script,
}
impl Settings {
    fn open(source: &str, path: PathBuf) -> Result<Self, Error> {
        let codec = Host::new().stack_depth(16).ty::<Prefs>().compile(CODEC)?;
        let panel = Panel::compile(source, &Prefs::declaration(), "settings", |module| {
            let saved = match std::fs::read_to_string(&path) {
                Ok(raw) => codec
                    .call::<Option<Prefs>>("decode", (raw,), 100_000)?
                    .ok_or("invalid settings JSON")?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let mut slots =
                        vec![Slot::default(); module.slots_for_depth(64).ok_or("frame limit")?];
                    let mut frames = vec![Frame::default(); 64];
                    module.function::<(), Prefs>("defaults")?.call(
                        &mut Vm::new(module, &mut slots, &mut frames),
                        (),
                        20_000,
                    )?
                }
                Err(e) => return Err(e.into()),
            };
            validate(&saved)?;
            Ok(Editor {
                draft: saved.clone(),
                saved,
            })
        })?;
        Ok(Self { panel, path, codec })
    }
}
fn validate(p: &Prefs) -> Result<(), Error> {
    if !(12..=24).contains(&p.size) {
        return Err("Font size must be between 12 and 24.".into());
    }
    Ok(())
}
fn persist(codec: &Script, path: &Path, p: &Prefs) -> Result<(), Error> {
    let json = codec.call::<String>("encode", (p.clone(),), 100_000)?;
    if json.is_empty() {
        return Err("Could not encode settings".into());
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    writeln!(file, "{json}")?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
impl TreeView for Settings {
    fn show(&mut self, ui: &mut Ui<'_>) {
        scroll().size_full().padding(24.).show(ui, |ui| {
            self.panel.show(ui, |event, old, next| {
                validate(&next.draft)?;
                validate(&next.saved)?;
                if event == Event::Submit {
                    if next.saved != next.draft || next.draft != old.draft {
                        return Err("Save must commit the current draft.".into());
                    }
                    persist(&self.codec, &self.path, &next.saved)?;
                } else if old.saved != next.saved {
                    return Err("Only submit may change saved preferences.".into());
                }
                Ok(())
            });
        });
    }
}
fn main() -> Result<(), Error> {
    let mut args = std::env::args_os().skip(1);
    let source = std::fs::read_to_string(args.next().ok_or("expected editor_settings.tyl")?)?;
    let path = PathBuf::from(args.next().ok_or("expected a settings JSON path")?);
    let settings = Settings::open(&source, path)?;
    plico_desktop::run_tree(
        settings,
        plico_desktop::WindowOptions::new()
            .title("Editor settings")
            .initial_inner_size(720, 680),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plico_tree::{Size, TreeTester};
    const SRC: &str = include_str!("editor_settings.tyl");
    #[test]
    fn real_controls_edit_save_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let app = Settings::open(SRC, path.clone()).unwrap();
        let mut ui = TreeTester::with_viewport(app, Size::new(720., 680.));
        assert!(ui.has_text("16 px"));
        ui.click_button("Larger");
        ui.frame();
        assert!(ui.has_text("17 px"));
        assert!(ui.has_text("Unsaved changes"));
        ui.click_toggle("Line numbers");
        ui.click_toggle("Word wrap");
        ui.frame();
        assert!(!path.exists());
        ui.click_button("Save changes");
        ui.frame();
        assert!(ui.has_text("Saved"));
        let expected = Prefs {
            size: 17,
            wrap: false,
            numbers: false,
        };
        assert_eq!(
            Settings::open(SRC, path).unwrap().panel.state().saved,
            expected
        );
        ui.click_button("Restore defaults");
        ui.frame();
        assert!(ui.has_text("16 px"));
        ui.click_button("Revert");
        ui.frame();
        assert_eq!(ui.view().panel.state().draft, expected);
    }
}

#[cfg(test)]
mod persistence_tests {
    use super::*;
    use plico_tree::{Size, TreeTester};
    const SRC: &str = include_str!("editor_settings.tyl");

    #[test]
    fn invalid_file_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        for data in ["broken", r#"{"size":80,"numbers":true,"wrap":false}"#] {
            std::fs::write(&path, data).unwrap();
            assert!(Settings::open(SRC, path.clone()).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), data);
        }
    }
    #[test]
    fn failed_write_preserves_draft_and_saved_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing/settings.json");
        let mut ui = TreeTester::with_viewport(
            Settings::open(SRC, path.clone()).unwrap(),
            Size::new(720., 680.),
        );
        ui.click_button("Smaller");
        ui.frame();
        ui.click_button("Save changes");
        ui.frame();
        let state = ui.view().panel.state();
        assert_eq!((state.draft.size, state.saved.size), (15, 16));
        assert!(ui.has_text("Unsaved changes"));
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        ui.click_button("Save changes");
        ui.frame();
        assert!(ui.has_text("Saved"));
        assert_eq!(
            Settings::open(SRC, path).unwrap().panel.state().saved.size,
            15
        );
    }
}
