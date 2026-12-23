#[cfg(feature = "compiler")]
use tyle::Host;
use tyle::Model;

struct HealthPage {
    selected: usize,
    counts: Vec<usize>,
    busy: bool,
    private_record: String,
}

#[tyle::model]
impl HealthPage {
    #[property]
    fn selected(&self) -> usize {
        self.selected
    }
    #[property]
    fn counts(&self) -> Vec<usize> {
        self.counts.clone()
    }
    #[action]
    fn select(&mut self, index: usize) {
        if index < self.counts.len() {
            self.selected = index;
        }
    }
    #[action]
    fn refresh(&mut self) {
        self.busy = true;
    }
    #[widget]
    fn matches(&self, ui: &mut String) {
        ui.push_str(&self.private_record);
    }
}

fn page() -> HealthPage {
    HealthPage {
        selected: 0,
        counts: vec![3, 1, 0, 2, 1],
        busy: false,
        private_record: "synthetic".into(),
    }
}

#[test]
fn host_owns_state_and_widgets() {
    let mut model = page();
    let before = model.snapshot();
    model.dispatch(HealthPageAction::Select(usize::MAX));
    assert!(before == model.snapshot());
    model.dispatch(HealthPageAction::Select(1));
    assert!(before != model.snapshot());
    let mut ui = String::new();
    model.render(HealthPageWidget::Matches, &mut ui);
    assert_eq!(ui, "synthetic");
}

#[cfg(feature = "compiler")]
#[test]
fn view_only_constructs_descriptors() {
    let mut model = page();
    let host = Host::new().model::<HealthPage>().model::<HealthPage>();
    let sdk = host.sdk().unwrap();
    assert!(!sdk.contains("private_record") && !sdk.contains("import fn"));
    let script = host
        .compile(
            r#"
        pub fn view(model:HealthPage)->HealthPageAction{model.select(model.counts[1])}
        pub fn retry(model:HealthPage)->HealthPageAction{model.refresh()}
        pub fn rows(model:HealthPage)->HealthPageWidget{model.matches()}
    "#,
        )
        .unwrap();
    let report = tyle_compiler::inspect::analyze(script.module(), &["view"]).unwrap();
    assert!(report.host_functions.declared.is_empty());
    assert!(!report.reachable.contains("rows"));
    let mut vm = script.workspace().unwrap();
    let event = vm
        .call::<HealthPageAction>("view", (model.snapshot(),))
        .unwrap();
    let retry = vm
        .call::<HealthPageAction>("retry", (model.snapshot(),))
        .unwrap();
    let widget = vm
        .call::<HealthPageWidget>("rows", (model.snapshot(),))
        .unwrap();
    assert_eq!(model.selected, 0);
    assert!(!model.busy);
    model.dispatch(event);
    model.dispatch(retry);
    assert!(model.busy);
    assert_eq!(model.selected, 1);
    let mut ui = String::new();
    model.render(widget, &mut ui);
    assert_eq!(ui, "synthetic");
    assert!(
        Host::new()
            .model::<HealthPage>()
            .compile("pub fn leak(m:HealthPage)->str{m.private_record}")
            .is_err()
    );
}

struct PathView<'a>(&'a std::path::Path);

#[tyle::model]
impl PathView<'_> {
    #[property]
    fn filename(&self) -> String {
        self.0.file_name().unwrap().to_string_lossy().into_owned()
    }
}

#[test]
fn borrowed_external_model() {
    let path = PathView(std::path::Path::new("/private/file.txt"));
    assert_eq!(path.snapshot().filename, "file.txt");
    #[cfg(feature = "compiler")]
    {
        let mut vm = Host::new()
            .model::<PathView>()
            .load("pub fn view(m:PathView)->str{m.filename}")
            .unwrap();
        assert_eq!(
            vm.call::<String>("view", (path.snapshot(),)).unwrap(),
            "file.txt"
        );
    }
}

#[cfg(feature = "compiler")]
#[test]
fn pruned_view_can_be_rebound_without_replacing_model() {
    #[tyle::import]
    trait Panel {
        fn view(model: HealthPageSnapshot) -> HealthPageAction;
    }
    let sdk = Host::new()
        .imports::<Panel>()
        .model::<HealthPage>()
        .sdk()
        .unwrap();
    let build = |body: &str| {
        let src = format!(
            "{sdk}
            pub fn view(model:HealthPage)->HealthPageAction{{{body}}}
            pub fn unused(model:HealthPage)->HealthPageWidget{{model.matches()}}"
        );
        let ir = tyle_compiler::compile_ir(src.as_bytes()).unwrap();
        let ir = tyle_compiler::inspect::prune(ir, &["view"]).unwrap();
        assert!(ir.function("unused").is_none());
        #[cfg(feature = "bytecode")]
        let module = tyle::Module::from_bytecode(&ir.to_bytecode().unwrap()).unwrap();
        #[cfg(not(feature = "bytecode"))]
        let module = tyle::Module::from_verified(tyle::vm::VerifiedModule::from_ir(ir));
        Panel::new(&module).unwrap()
    };
    let mut state = page();
    let panel = build("model.select(index:model.counts[1])");
    state.dispatch(panel.view(state.snapshot()).unwrap());
    assert_eq!(state.selected, 1);
    let panel = build("model.refresh()");
    state.dispatch(panel.view(state.snapshot()).unwrap());
    assert!(state.busy);
    assert_eq!(state.selected, 1);
}

#[test]
fn snapshot_names_are_stable_across_package_boundaries() {
    use tyle::Tyle;
    assert_eq!(HealthPageSnapshot::name(), "HealthPage");
    assert!(HealthPageSnapshot::public_declaration().starts_with("pub struct HealthPage{"));
    assert!(!HealthPageSnapshot::public_declaration().contains("private_record"));
}

#[test]
fn adapter_receives_only_marked_widgets() {
    macro_rules! capture {
        ($name:ident, $snapshot:ident, [($method:ident,$installer:ident)]) => {
            const WIDGET: &str = stringify!($method);
        };
    }
    struct Context<'a>(&'a mut usize);
    struct Example;
    #[tyle::model(adapter = capture)]
    impl Example {
        #[property]
        fn count(&self) -> usize {
            3
        }
        #[widget]
        fn rows(&self, cx: &mut Context<'_>) {
            *cx.0 = self.count();
        }
    }
    let mut count = 0;
    Example.render(ExampleWidget::Rows, &mut Context(&mut count));
    assert_eq!(count, 3);
    assert_eq!(WIDGET, "rows");
}
