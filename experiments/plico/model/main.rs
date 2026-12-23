include!("health.rs");
use plico_tree::{TreeTester, TreeView};
use plico_tyle::ModelPanel;
#[cfg(feature = "preview")]
use plico_tyle::NativeComponents;
#[cfg(feature = "preview")]
const VIEW: &str = include_str!("health.tyl");

struct View(ModelPanel<HealthPage>);
impl TreeView for View {
    fn show(&mut self, ui: &mut Ui) {
        self.0.show(ui).unwrap();
    }
}

fn exercise(panel: ModelPanel<HealthPage>) -> TreeTester<View> {
    let mut ui = TreeTester::new(View(panel));
    assert!(ui.has_text("Vault health"));
    assert!(ui.has_text("Category 0"));
    assert_eq!(ui.view().0.model().refreshes, 0);
    ui.click_button("Weak");
    assert_eq!(ui.view().0.model().selected, 1);
    ui.resize(811, 611);
    assert!(ui.has_text("Category 1"));
    ui.click_button("Refresh");
    assert_eq!(ui.view().0.model().refreshes, 1);
    ui
}

#[cfg(feature = "preview")]
fn preview() {
    let mut ui = exercise(
        ModelPanel::compile(HealthPage::default(), VIEW, NativeComponents::default()).unwrap(),
    );
    assert!(ui.view_mut().0.reload("pub fn view(").is_err());
    ui.click_button("Refresh");
    assert_eq!(ui.view().0.model().refreshes, 2);
    use plico_renderer::{Point, SemanticRole, UiEvent};
    let [x, y, w, h] = ui.node_bounds(SemanticRole::Button, "Refresh");
    let [down, up] = UiEvent::click(Point {
        x: (x + w / 2.).into(),
        y: (y + h / 2.).into(),
    });
    ui.dispatch_event(down);
    ui.view_mut()
        .0
        .reload(&VIEW.replace("Refresh", "Retry"))
        .unwrap();
    ui.frame();
    ui.dispatch_event(up);
    assert_eq!(
        ui.view().0.model().refreshes,
        2,
        "old press reached new panel"
    );
    ui.resize(810, 610);
    ui.click_button("Retry");
    assert_eq!(ui.view().0.model().refreshes, 3);
    ui.view_mut()
        .0
        .set_language(|s| if s == "Vault health" { "健康" } else { s })
        .unwrap();
    ui.resize(820, 620);
    assert!(ui.has_text("健康"));
}

fn main() {
    #[cfg(feature = "preview")]
    preview();
    let package = plico_tyle::include_package!("health");
    exercise(ModelPanel::from_package(HealthPage::default(), package).unwrap());
}
