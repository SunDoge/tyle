use plico_tree::prelude::*;

#[derive(Default)]
struct HealthPage {
    selected: usize,
    refreshes: usize,
}

#[tyle::model(adapter = plico_tyle::panel_model)]
impl HealthPage {
    #[property]
    fn selected(&self) -> usize {
        self.selected
    }

    #[action]
    fn select(&mut self, index: usize) {
        if index < 5 {
            self.selected = index;
        }
    }

    #[action]
    fn refresh(&mut self) {
        self.refreshes += 1;
    }

    #[widget]
    fn matches(&self, ui: &mut Ui<'_>) {
        text(format!("Category {}", self.selected)).show(ui);
    }

    #[widget]
    #[inline(never)]
    fn unused(&self, _ui: &mut Ui<'_>) {
        panic!("unused renderer")
    }
}
