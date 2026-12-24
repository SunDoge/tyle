#![cfg(feature = "compiler")]
use std::{
    sync::Arc,
    task::{Context, Poll, Waker},
};
use tyle::{Host, Trap, Tyle};

#[derive(Tyle)]
#[tyle(opaque)]
struct Vault(Arc<()>);
#[tyle::export]
impl Vault {
    pub async fn counts(&self, offset: i64) -> i64 {
        40 + offset
    }
    pub async fn wait(&self) {
        let _guard = self.0.clone();
        std::future::pending::<()>().await
    }
}

const PAGE: &str = r#"
#[component]
struct HealthPage { vault:Vault, count:i64=0 }
interface Mount { fn mount(); }
interface View { #[no_suspend] fn view()->i64; }
impl HealthPage {
    pub fn mount(&mut self){ spawn self.refresh(); }
    fn refresh(&mut self){
        let h=spawn self.vault.counts(2);
        self.count=h.join();
    }
    pub fn block(&self){ spawn self.stall(); }
    fn stall(&self){self.vault.wait();}
    #[no_suspend] pub fn view(&self)->i64{self.count}
    pub fn add(&mut self,delta:i64){self.count+=delta;}
}
pub fn create(vault:Vault)->&mut HealthPage{
    let mut page=HealthPage{vault:vault};
    &mut page
}
"#;

#[test]
fn health_page() {
    let mut compiler = tyle::extension::Compiler::default();
    compiler.register(Component).unwrap();
    let (script, artifacts) = Host::new()
        .export(Vault::binding(1))
        .compile_with(&compiler, PAGE)
        .unwrap();
    assert_eq!(
        artifacts.get::<Component>("HealthPage").unwrap(),
        &["mount", "refresh", "block", "stall", "view", "add"]
    );
    let mut space = script.workspace().unwrap();
    let mut session = space.session().unwrap();
    let guard = Arc::new(());
    let page = session
        .instantiate("create", (Arc::new(Vault(guard.clone())),), 5000)
        .unwrap();
    assert!(page.implements("Mount"));
    assert!(!page.implements("Missing"));
    let view = page.interface_method::<(), i64>("View", "view").unwrap();
    assert_eq!(view.call(&mut session, (), 5000).unwrap(), 0);
    let mount = page.interface_method::<(), ()>("Mount", "mount").unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(
        Box::pin(mount.call_async(&mut session, (), 5000))
            .as_mut()
            .poll(&mut cx),
        Poll::Ready(Ok(()))
    ));
    session.collect();
    assert_eq!(view.call(&mut session, (), 5000).unwrap(), 42);
    let block = page.method::<(), ()>("block").unwrap();
    let mut pending = Box::pin(block.call_async(&mut session, (), 5000));
    assert!(pending.as_mut().poll(&mut cx).is_pending());
    assert_eq!(Arc::strong_count(&guard), 3);
    drop(pending);
    assert_eq!(Arc::strong_count(&guard), 2);
    page.method::<(i64,), ()>("add")
        .unwrap()
        .call(&mut session, (1,), 5000)
        .unwrap();
    assert_eq!(view.call(&mut session, (), 5000).unwrap(), 43);
    assert!(matches!(
        page.method::<(), ()>("refresh"),
        Err(Trap::PermissionDenied)
    ));
    assert!(matches!(
        page.method::<(), bool>("view"),
        Err(Trap::SignatureMismatch)
    ));
    let mut other = script.workspace().unwrap();
    assert_eq!(
        view.call(&mut other.session().unwrap(), (), 5000)
            .unwrap_err()
            .trap,
        Trap::InvalidHandle
    );
    drop((page, block, mount));
    session.collect();
    assert_eq!(view.call(&mut session, (), 5000).unwrap(), 43);
    drop(view);
    session.collect();
    assert_eq!(Arc::strong_count(&guard), 1);
}
struct Component;
impl tyle::extension::Extension for Component {
    const ATTRIBUTE: &'static str = "component";
    type Artifact = Vec<String>;
    fn extract_struct(
        &self,
        item: tyle::extension::StructView<'_>,
    ) -> Result<Self::Artifact, tyle::Diagnostic> {
        assert_eq!(item.module.registry().name(item.ty), "HealthPage");
        Ok(item.methods.iter().map(|m| m.name.to_owned()).collect())
    }
}

#[test]
fn static_guards() {
    for source in [
        "#[no_suspend] fn render(v:Vault)->i64{v.counts(2)}",
        "struct S{} impl S{fn update(&mut self){}} fn f(s:&S){spawn s.update();}",
        "struct S{} impl S{fn update(&mut self){}} #[no_suspend] fn f(s:&mut S){spawn s.update();}",
    ] {
        assert!(
            Host::new()
                .export(Vault::binding(1))
                .compile(source)
                .is_err(),
            "{source}"
        );
    }
}

#[test]
fn readonly_factory() {
    let script=Host::new().compile("struct S{x:i64} impl S{pub fn update(&mut self){self.x+=1;} pub fn read(self)->i64{self.x}} pub fn make()->&S{let s=S{x:7};&s}").unwrap();
    let mut space = script.workspace().unwrap();
    let mut session = space.session().unwrap();
    let s = session.instantiate("make", (), 1000).unwrap();
    assert!(matches!(
        s.method::<(), ()>("update"),
        Err(Trap::PermissionDenied)
    ));
    assert_eq!(
        s.method::<(), i64>("read")
            .unwrap()
            .call(&mut session, (), 1000)
            .unwrap(),
        7
    );
}

#[test]
fn async_opaque_through_interface() {
    let source = r#"
        interface Source { fn counts(offset:i64)->i64; }
        fn read(s:Source)->i64{s.counts(2)}
        pub fn load(v:Vault)->i64{read(v)}
    "#;
    let script = Host::new()
        .export(Vault::binding(1))
        .compile(source)
        .unwrap();
    let mut workspace = script.workspace().unwrap();
    let mut session = workspace.session().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut call =
        Box::pin(session.call_async::<i64>("load", (Arc::new(Vault(Arc::new(()))),), 5000));
    assert!(matches!(call.as_mut().poll(&mut cx), Poll::Ready(Ok(42))));
    let invalid = source.replace("fn counts", "#[no_suspend] fn counts");
    assert!(
        Host::new()
            .export(Vault::binding(1))
            .compile(&invalid)
            .is_err()
    );
}
