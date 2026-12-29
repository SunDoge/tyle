# Rust 与 Tyle 互调用

## 加载类型化配置

启用默认的 compiler 功能后，用 `Config<T>` 读取单个 UTF-8 文件。宿主注册返回类型、嵌套类型和可选上下文。脚本不需要重复声明这些结构体。

```rust
use tyle::{Config, ConfigError, Tyle, ValidationIssue};

#[derive(Tyle)]
struct Settings {
    #[tyle(default = 80)]
    port: i64,
    names: Vec<String>,
}

fn settings() -> Result<Settings, ConfigError> {
    Config::<Settings>::new()
        .validate(|cfg, issues| {
            if !(1..=65535).contains(&cfg.port) {
                issues.push(ValidationIssue::new("port", "端口应在 1 到 65535 之间"));
            }
        })
        .load("config.tyl")
}
```

对应的 `config.tyl` 可以直接返回配置。

```tyl
pub fn config() -> Settings {
    let common = ["src"];
    .{names: [..common, "tests"]}
}
```

- `Config::<Settings>::new().vfs(fs).load("config.tyl")?` 通过[宿主提供的只读源码树](MODULES.md#宿主提供只读源码树)加载配置及其导入。也可通过 `Config::from_host` 复用设置过 VFS 的宿主。不指定 VFS 时，`.load(path)` 仍按原方式读取单个磁盘文件。
- `.load_str(source)` 从内存读取。使用 `.context(ctx)` 时，入口改为 `pub fn config(ctx: Context) -> Settings`，Rust 的 Context 同样派生 Tyle。
- 入口也可返回 `Result<Settings, Vec<ValidationIssue>>`，例如 `.Err([.{path: "port", message: "端口冲突"}])`。脚本只执行一次，成功后再依次运行 Rust 校验。脚本里的 `schema::validate_all` 需要显式调用。
- `ConfigError::Load` 保留绑定、编译、读取或执行错误。`ConfigError::Validation` 提供文件名和多条问题。直接返回的字面量可以按字段路径定位，行列从 1 开始，字节区间左闭右开。条件分支、函数计算和展开后下标等无法确定来源时，位置可能为空。
- 需要限制预算或提供能力时使用 `Config::<Settings>::from_host(Host::new().fuel(100_000))`。读取配置文件由 Rust 完成，默认不授予脚本文件访问权限。

## 用 `#[tyle::model]` 声明页面模型

宿主拥有可变状态。脚本拿到一个按值传递的快照，返回动作或原生组件描述。调用脚本时无需把 Rust 实例注册进 VM。

```rust
use tyle::{Host, Model};

struct HealthPage {
    selected: usize,
    counts: Vec<usize>,
}

#[tyle::model]
impl HealthPage {
    #[property]
    fn selected(&self) -> usize { self.selected }

    #[property]
    fn counts(&self) -> Vec<usize> { self.counts.clone() }

    #[action]
    fn select(&mut self, index: usize) {
        if index < self.counts.len() {
            self.selected = index;
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut page = HealthPage { selected: 0, counts: vec![2, 1] };
    let mut view = Host::new().model::<HealthPage>().load(
        "pub fn next(m: HealthPage) -> HealthPageAction { m.select(index: 1) }"
    )?;
    let on_click = view.call::<HealthPageAction>("next", (page.snapshot(),))?;
    assert_eq!(page.selected, 0);
    // 实际 GUI 在确认对应按钮被点击后才分发。
    page.dispatch(on_click);
    assert_eq!(page.selected, 1);
    Ok(())
}
```

- `#[property]` 接受 `&self`，返回拥有所有权的值。宏生成 `HealthPageSnapshot`，脚本中的公开结构体名为 `HealthPage`。快照实现 `Clone + PartialEq`，可作为缓存比较依据。每次调用 `snapshot()` 都会执行所有 getter，大集合先按页截取。语言、视口、脚本版本等外部依赖仍要纳入缓存失效条件。
- `#[action]` 接受 `&mut self` 和具名参数，省略返回类型。宏生成 `HealthPageAction::Select(usize)` 等变体。Tyle 的 `m.select(index)` 只构造描述，未授权任何 Rust 回调。脚本也能直接构造枚举。分发前仍须核对当前会话、授权、数据版本及参数范围。密码、密钥、解密能力和真实记录留在宿主。
- `#[widget] fn matches(&self, ui: &mut Ui)` 生成 `HealthPageWidget::Matches`。所有组件共享同一种具体 UI 上下文。宿主用 `page.render(widget, ui)` 渲染。UI 框架负责将事件和组件描述保存在对应节点上，并在页面替换或锁定时清理旧描述。
- 外部类型用本地包装器，例如 `struct PathView<'a>(&'a std::path::Path);`，在 `#[tyle::model] impl PathView<'_>` 中只标注允许导出的方法。无需修改依赖库。首版支持具体类型的固有 impl，每个模型至少一个属性。生成类型与模型位于同一 Rust 模块。
- 在构建阶段调用 `Host::new().model::<HealthPage>().sdk()?` 生成普通 Tyle 声明，可与 `#[tyle::import]` 共用。按入口调用 `inspect::prune` 可以裁剪脚本函数。它不会裁剪 Rust 枚举的分发分支。热更新时先验证新视图签名，再替换旧视图，Rust 状态独立保留。

[完整测试](../crates/tyle/tests/model.rs)覆盖原生组件、外部类型、静态扫描、字节码重载与私有字段检查。

### Plico 保留树适配器

在 Rust 模型上使用 `#[tyle::model(adapter = plico_tyle::panel_model)]`。适配器复用 Tyle 的签名和快照，生成每个原生组件的独立安装函数。Plico 的绘制上下文借自当前帧，组件签名写成 `#[widget] fn matches(&self, ui: &mut Ui<'_>)`。模型由面板持有，必须满足 `'static`。组件可以重复挂载，不能假定脚本只调用一次。

```tyle
pub fn view(model: HealthPage) -> void {
    column().show() {
        text(tr("Vault health")).show();
        button("Refresh", model.refresh()).show();
        button("Weak", model.select(index: 1)).show();
        model.matches().show();
    }
}
```

Plico 将动作枚举保存在当前声明的事件表里，按钮只传递内部索引。脚本调用 `model.refresh()` 生成与现有 `str` 按钮协议兼容的事件标识。宿主在挂载结束后将激活的标识解析为 Rust 枚举，再分发动作。不要持久化标识或把它当成授权凭据。应用仍须在动作内部检查锁定状态、权限和数据范围。

- 开发时用 `ModelPanel::compile(model, source, components)`，在 `show(ui)` 时比较快照。用 `reload` 替换视图，失败时保留原来的声明和 Rust 状态。用 `set_language` 更新翻译并清除旧的翻译缓存。
- 构建时用 `build_model_package::<HealthPage>(root, "", &["view"], &[])`，将字节码和按可达性选出的安装函数写入 `OUT_DIR`。运行时用 `ModelPanel::from_package(model, plico_tyle::include_package!("health"))`。模型名须在包含生成文件的位置可见。裁剪粒度是原生组件及整张事件表，单个动作仍走同一个枚举分发。
- 每次挂载都会提取快照。快照、语言或视图变化时会换用新的输入身份，防止上次按下的鼠标在新页面触发动作，也可能重置子树局部状态。锁定或退出时应卸载面板并清理敏感数据。

[合成健康页](../experiments/plico/model/health.rs)与[构建脚本](../experiments/plico/model/build.rs)使用同一份模型。两个工作区都需要包含适配器改动。在 Tyle 仓库执行以下命令，用独立的 Cargo 工程验证热重载和仅字节码的回放。安装了 `nm` 时还会检查宿主二进制中的组件符号。

```sh
experiments/plico/model/check.sh /path/to/plico
```

## 标准输出

`dbg(expr)` 复用 stderr 授权。用 `Host::new().stderr(std::io::stderr())` 开启，单独授权 stdout 无法使用。直接编译的内存脚本显示 `<script>`，通过 `Project::set_source_name` 可以为单文件编译指定显示名。见[调试表达式](LANGUAGE.md#调试表达式)。

`Host::stdout` 和 `Host::stderr` 分别接受实现 `std::io::Write + Send + 'static` 的对象，例如 `Host::new().stdout(std::io::stdout()).stderr(std::io::stderr())`。只需捕获一条流时，可以共享一块缓冲区。

```rust
use std::sync::{Arc, Mutex};
use tyle::{Host, vm::OutputStream};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = Arc::new(Mutex::new(Vec::new()));
    let mut app = Host::new()
        .output(OutputStream::Stdout, out.clone())
        .load(r#"pub fn greet(name:str) { println("Hello, ${name}!"); }"#)?;
    app.call::<()>("greet", ("Tyle".to_string(),))?;
    assert_eq!(*out.lock().unwrap(), b"Hello, Tyle!\n");
    Ok(())
}
```

低层使用 `runtime.grant_output(module.registry(), OutputStream::Stdout, out.clone())`。未授权的流在链接时返回 PermissionDenied。每个调用在持锁状态下同步写入并刷新，失败触发 T015 HostError，可能已经写出部分内容。不要在进入脚本时持有同一把锁。共享缓冲区跨调用保留，处理外部输入时请给 writer 设置容量和超时限制。fuel 不限制宿主阻塞时间。

## 从 Rust 绑定一组 Tyle 入口

`#[tyle::import]` 将一组函数声明转换为同名 Rust 结构体。构造时一次检查所有入口的可见性、参数顺序和返回类型，成功后可直接调用方法。

```rust
#[tyle::import]
trait Panel {
    fn title() -> String;
    #[tyle(depth = 8, fuel = 500)]
    fn add(left: i64, right: i64) -> i64;
}

let module = tyle::Module::compile(r#"
    pub fn title() -> str { return "Panel"; }
    pub fn add(left: i64, right: i64) -> i64 { return left + right; }
"#).unwrap();
let panel = Panel::new(&module).unwrap();
assert_eq!(panel.title().unwrap(), "Panel");
assert_eq!(panel.add(2, 3).unwrap(), 5);
```

- 构建时用 `tyle::Host::new().imports::<Panel>().sdk()?` 自动收集输入和输出的类型声明，包含实现 `#[derive(tyle::Tyle)]` 的嵌套类型。脚本仍需显式定义同名公开函数。
- 运行时可用 `Module::from_bytecode` 替代源码编译。生成的调用器仅依赖 VM，持有原模块和已验证的函数索引。热更新时先构造新调用器并校验业务数据，全部成功后再替换旧实例。
- 签名省略 `self`。生成的方法接收 `&self`，返回 `Result<T, tyle::Failure>`。绑定失败时 `tyle::ImportError` 包含入口名和具体的 `Trap`。方法名 `new` 保留给构造函数。
- 每次调用创建独立 VM，默认栈深 32、执行预算 50,000。可用 `#[tyle::import(depth = 16, fuel = 1000)]` 统一调整，方法级参数优先。支持同步函数和自有返回值。需要共享堆、宿主授权或异步运行时，使用 `Module::function` 及 `Callback` 手动传入 VM。
- `#[tyle::export]` 用于相反方向，向脚本开放 Rust 函数。`Host::imports` 只收集类型，不授予脚本调用宿主函数的权限。

## 最短路径

在 Rust 宿主中依赖 `tyle`，用 `Host` 声明脚本可以调用的函数。下面的脚本直接调用 Rust 闭包。

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bias = 2_i64;
    let mut script = tyle::Host::new()
        .bind("adjust", 10, move |n: i64| n.saturating_add(bias))
        .fuel(1_000)
        .load("pub fn run(n:i64)->i64 { adjust(n) }")?;
    let answer: i64 = script.call("run", (40_i64,))?;
    assert_eq!(answer, 42);
    Ok(())
}
```

10 是每次进入 adjust 前扣除的 fuel，1,000 是此次脚本调用的总预算。宿主函数处理脚本提供的数值时也应考虑溢出。运行 `cargo run -q -p tyle --example bindings` 可查看[完整 Rust 示例](../crates/tyle/examples/bindings.rs)与[脚本](../examples/bindings.tyl)，输出 42。

加载单文件时把 `load(source)` 换成 `load_file(path)`。宿主只读取一个有大小限制的 UTF-8 文件，脚本没有文件权限。两者都返回 Workspace，自动分配并复用栈，`stack_bytes()` 返回槽和帧占用的字节数。只有 `pub fn` 可以作为绑定入口。

`load` 和 `load_file` 自动压缩验证后的 IR。需要直接检查或改写 IR 时，可用 `Host::compile` 保留普通表示。底层压缩与指令格式可以独立选择，见[运行时设计](RUNTIME.md)。

```rust
let mut app = tyle::Host::new()
    .stack_depth(64)
    .task_limit(8)
    .fuel(1_000_000)
    .heap_limits(tyle::vm::Limits { bytes: 4 << 20, ..Default::default() })
    .gc_step_limit(512)
    .load_file("settings.tyl")?;
let title: String = app.call("title", ())?;
```

以上是默认值。任务数包含入口，取值 1 到 32，任务共享栈和本次 fuel。堆上限独立于栈、编译器、宿主分配和进程总内存。Workspace 的 `call` 和 `call_async` 每次建立独立堆与授权。频繁调用时用 `let mut session = app.session()?` 共享堆和闭包，调用 `session.call("title", (), 100_000)?` 时显式指定本次预算。可通过 `session.set_profiling(true)` 和 `session.profile()` 查看会话累计数据。

- `bind` 和 `bind_async` 从函数签名生成导入。脚本里省略对应的 import。支持 0 至 8 个自有参数，闭包需要 Clone、Send、Sync 和静态生命周期。异步调用由宿主执行器驱动。
- `#[derive(tyle::Tyle)]` 生成的结构体和枚举会按签名自动收集，包含嵌套字段和容器元素。同名冲突、递归派生、未授权调用在编译或链接时返回 BindError。仅脚本入口使用的自定义类型用 `.ty::<Prefs>()` 加入。声明追加到源码之后，用户代码的字节位置保持不变。
- 已标记 `#[tyle::export]` 的函数可用 `.export(score::binding(10))` 装入，同步导入需要借用 `&str` 或 `&[u8]` 时也用这种方式。
- Script 共享已验证模块。每次 call 或 call_async 使用独立的堆、栈及绑定闭包副本，返回自有值。默认分配 64 帧，可通过 `.stack_depth(32)` 调整。跨调用共享状态可捕获 Arc。通过 `script.module().function` 可提前取得函数句柄。
- 需要指定分配器、长期持有脚本对象或自行调度时使用下方 Module 与 Vm 接口。

### 批量注册 Rust 导入

`Host::exports` 接受产生 `Binding` 的迭代器。`tyle::exports!` 可将多个已标记的函数组合成数组。每个导入分别声明 fuel 成本，类型按函数签名收集。

```rust
#[tyle::export]
fn width(text: &str) -> i64 { text.chars().count() as i64 }

#[tyle::export]
async fn version() -> String { "0.2".into() }

let mut app = tyle::Host::new()
    .exports(tyle::exports![width => 8, version => 20])
    .load(r#"pub fn size() -> i64 { width("Tyle") }"#)?;
assert_eq!(app.call::<i64>("size", ())?, 4);
```

[网络面板](../experiments/plico/updates.rs)使用的异步注册方式如下。宿主保留客户端和授权地址，脚本只调用 fetch_feed。

```rust
let script = tyle::Host::new()
    .bind_async("fetch_feed", 100, move || {
        download(client.clone(), endpoint.clone())
    })
    .compile(include_str!("fetch.tyl"))?;
let reply: Result<String, String> = script.call_async("load", (), 100_000).await?;
```

## 从 Rust 同步默认值和比较

```rust
#[derive(tyle::Tyle)]
#[tyle(eq)]
struct Prefs {
    #[tyle(default = 16)]
    size: i64,
    #[tyle(default = true)]
    wrap: bool,
}

#[tyle::export]
fn resize(prefs: Prefs, #[tyle(default = 1)] delta: i64) -> Prefs {
    Prefs { size: prefs.size + delta, ..prefs }
}
```

用 `.export(resize::binding(1))` 注册后，脚本可以写 `resize(Prefs {}) != Prefs {}`。具名字段和导出函数或 trait 方法的参数支持数值、布尔、字符串、`[]` 和 `None`。导出宏保留可用的 Rust 参数名，解构模式及保留字回退到 `arg0` 等名称。原来使用编号命名实参的调用方需要按生成的声明更新。

`#[tyle(eq)]` 显式生成 Tyle 的 `#[derive(Eq)]`。Rust 的 Default、PartialEq 和 Eq 由宿主独立定义。普通声明和包公开声明都携带这些标记，VM 仍按完整签名调用，宿主收到的是补齐后的参数。手写 Tyle 声明时，布局校验只核对类型和字段，不核对默认值或比较标记。

## 重复调用与扩展

```rust
let mut workspace = script.workspace()?;
let mut session = workspace.session()?;
for n in 0_i64..10 {
    let value: i64 = session.call("run", (n,), 1_000)?;
    assert_eq!(value, n + 2);
}
```

原来的 with_vm 闭包接口已移除。Workspace 复用帧和寄存器存储。每个 Session 拥有独立的堆和导入闭包副本，可多次调用 call 和 call_async。丢弃正在等待的调用会取消该调用，之后仍能继续使用当前 Session。结束 Session 后再次调用 workspace.session() 可获得新的堆，宿主通过 Arc 共享的外部状态仍会保留。长时间持有 Session 会累积堆对象，建议按任务或一批界面绑定划分生命周期。

编译器扩展用 `Host::new().ty::<Editor>().compile_with(&compiler, source)?` 同时获得 Script 和 Artifacts。类型声明追加在用户代码之后，支持嵌套派生类型。见 [Plico 面板](../experiments/plico/panel.rs)。

使用 `cargo run --locked -q -p tyle --release --example call_bench` 测量查找和重复调用。基准查找最后一个函数，每组预编译一次，测量 20 万次查找及各 2 万次独立调用和会话调用。输入为一个 i64，返回值是输入加一。会话列不含开启会话的时间。

## 调用入口与授权

```rust
let module = tyle::Module::compile("pub fn add(x:i64,y:i64)->i64{return x+y;}").unwrap();
let add = module.function::<(i64, i64), i64>("add").unwrap();
let mut slots = vec![tyle::vm::Slot::default(); module.slots_for_depth(1).unwrap()];
let mut frames = [tyle::vm::Frame::default()];
let mut vm = tyle::Vm::new(&module, &mut slots, &mut frames);
assert_eq!(add.call(&mut vm, (20, 22), 100), Ok(42));
```

- `pub fn` 允许类型化查找。查找时核对 0 至 8 个参数和结果类型，缓存函数索引。单参数写成 `(arg,)`。调用仍检查模块身份、签名、权限、工作区和 fuel。
- Rust 自由函数上的 `#[tyle::export]` 生成同名模块，提供 `declaration()` 与 `grant(&module, &mut vm.runtime, cost)`。声明由宿主在编译前拼入源文件，成本在导入执行前扣除。用 `vm.runtime.link(&module)` 在启动前检查所有导入。注册过宏绑定的 Runtime 只接受当前注册表，替换模块后重新创建 Runtime 并显式授权。
- `#[derive(Tyle)] #[tyle(opaque)]` 为具体 Rust 结构体或枚举生成同名 opaque 声明。字段保持私有。高层绑定只接受 `Arc<T>`，不能直接传入 T、&T 或 Box<T>。借用对象使用底层 [tyle::vm::HostPtr](RUNTIME.md#rust-对象与动态分发)。

- `#[tyle::export] trait Widget` 生成 `WidgetBinding`，其声明包括 `interface Widget`、`opaque RustWidget`、`WidgetAdapter` 和方法导入。用 `WidgetBinding::grant` 一次授权整个 trait，返回 `HostPtr<Box<dyn Widget + Send + Sync>>`。只开放部分能力时应拆分 trait。支持同步的具体 `&self` 方法。例如 Rust 的 `fn draw(&self, scale: i64) -> i64` 生成接口签名 `fn draw(scale: i64) -> i64`，适配器实现保留 `self`。虚调用由 Rust 完成。参见[可运行测试](../crates/tyle/tests/bindings.rs)。
- 绑定宏依赖 Rust crate 名 `tyle`。生成的声明参与正常的名称检查和语法检查，源位置按拼接后的文本计算。程序员仍需选择权限、执行预算和宿主对象的生命周期。

## 由脚本持有状态

Rust 通过公开工厂创建脚本实例。脚本持有字段和业务服务句柄，宿主可以缓存绑定到实例的方法。下例的 Vault 由 Rust 的 `#[tyle::export] impl Vault` 提供异步方法 `counts(&self, offset: i64) -> i64`。

```tyle
struct HealthPage { vault: Vault, count: i64 = 0 }
interface Mount { fn mount(); }
interface View { #[no_suspend] fn view() -> i64; }

impl HealthPage {
    pub fn mount(&mut self) { spawn self.refresh(); }
    fn refresh(&mut self) {
        let h = spawn self.vault.counts(2);
        self.count = h.join();
    }
    #[no_suspend] pub fn view(&self) -> i64 { self.count }
}

pub fn create(vault: Vault) -> &mut HealthPage {
    let mut page = HealthPage { vault: vault };
    &mut page
}
```

```rust
let mut session = workspace.session()?;
let page = session.instantiate("create", (vault,), 5000)?;
let view = page.interface_method::<(), i64>("View", "view")?;
if page.implements("Mount") {
    let mount = page.interface_method::<(), ()>("Mount", "mount")?;
    mount.call_async(&mut session, (), 5000).await?;
}
let count = view.call(&mut session, (), 5000)?;
```

- 工厂同步返回 `&T` 或 `&mut T`。只读引用不能调用可写方法。直接绑定用 `page.method::<A, R>("name")`。接口检查使用编译器生成的成员信息，宿主调用仍要求实现方法为 `pub`。
- Instance 和缓存的 Method 都保活实例，限定在创建它的 Session 内使用。卸载时释放全部句柄，随后 GC 可以回收关联对象。热重载后需重新创建实例和方法。
- `spawn` 支持具体接收者的方法。无句柄的调用须返回 void。子任务属于本次调用，丢弃未完成的 `call_async` future 会取消整棵任务树，已产生的外部副作用无法撤销。直接等待 `call_async` 时 Rust 会独占借用 Session。需要交错渲染时使用下面的 `Session::spawn`。
- 宿主可注册 `Extension::extract_struct` 处理带自定义属性的非泛型结构体，例如 `#[component]`。通过 `StructView.ty` 和 `module.registry()` 读取字段，`methods` 包含普通脚本方法的已检查语法，接收者在参数零位。用 `Host::compile_with` 编译，按结构体名取回产物。未注册的属性会报错。

[完整健康页集成测试](../crates/tyle/tests/instances.rs) 覆盖异步方法、取消、可见性、接口、GC 和实例隔离。运行 `cargo test -p tyle --test instances`。

### 在同一 Session 中交错加载和渲染

页面的 `mount` 可以直接调用异步方法。Rust 在挂载时排队一次，保留返回的 `TaskHandle<()>`。排队本身不运行脚本，需要安排第一次轮询。

```rust
let mount = page.interface_method::<(), ()>("Mount", "mount")?;
let loading = session.spawn(&mount, (), 100_000)?;
let view = page.interface_method::<(), i64>("View", "view")?;
```

每次收到唤醒或渲染一帧时，传入宿主的 `Context`。它的 Waker 应能请求下一次调度。下面的代码允许任务等待网络时继续处理输入和渲染。

```rust
session.poll_tasks(cx, 2_000);
if let std::task::Poll::Ready(result) = session.task_result(&loading) {
    result?;
}
let count = view.call(&mut session, (), 5_000)?;
```

- `poll_tasks` 在已就绪的调用之间轮转，返回本轮结束的调用数量，包含失败。每个调用的结果各自保留。只推进一个用 `session.poll_task(&loading, cx, budget)`。预算为零时不推进。顶层公开函数可用 `session.spawn_function::<String>("fetch", (id,), fuel)`。
- 宿主控制轮询，同一时间只有一个调用执行脚本。每次轮询的指令预算独立于各自的总 fuel。等待中的 Rust future 通过 Waker 通知宿主。宿主同步函数、future 的一次 poll、栈保存和 GC 的耗时不受指令预算硬性约束。
- `session.cancel(&loading)` 取消本次调用及其脚本子任务，句柄返回 `Trap::Cancelled`。释放句柄只放弃结果。释放 Session 或调用 `session.cancel_tasks()` 会取消所有未完成任务。副作用和已写入的页面状态不会自动回滚。刷新时可以先取消上一次请求，避免旧结果覆盖新状态。
- `task_limit` 分别限制 Session 中排队或挂起的调用数以及每次调用内部的脚本任务数。各调用共享 GC 堆，独立保存执行栈和等待状态。栈副本、队列和 GC 根列表使用宿主内存，需单独预算。子任务的 join、scope 和 Channel 等待队列仅在所属调用组内调度。构建动作日志或未提交的宿主命令批次需要独占调用。
- [交错执行测试](../crates/tyle/tests/session_tasks.rs) 演示两个请求乱序完成、跨线程唤醒、期间更新页面、取消和强制 GC。运行 `cargo test -p tyle --test session_tasks`。

## 导出 opaque 方法

```rust
use std::sync::Arc;
use tyle::{Host, Tyle};

#[derive(Tyle)]
#[tyle(opaque)]
struct Window { width: i64 }

#[tyle::export]
impl Window {
    pub fn width(&self) -> i64 { self.width }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = Host::new().export(Window::binding(2)).load(
        "pub fn measure(w: Window) -> i64 { w.width() }"
    )?;
    assert_eq!(app.call::<i64>("measure", (Arc::new(Window { width: 800 }),))?, 800);
    Ok(())
}
```

每个类型用一个带标记的固有 impl 集中列出要导出的方法。宏收集其中的 `pub fn` 和 `pub async fn`，要求非泛型和 `&self`，其他公开函数请放到未标记的 impl 中。支持命名实参、`#[tyle(default = ...)]` 参数以及返回 `Arc<Self>`。同步方法在调用期间借用堆持有的 Arc。异步方法生成 `#[suspend] import fn`，在挂起前克隆接收者 Arc 并解码自有参数。Future 和输出须满足 `Send + 'static`。脚本可以直接调用或通过接口调用，`#[no_suspend]` 路径不能调用异步方法。

`Window::binding(cost)` 生成整组绑定，默认按 cost 收费。可在单个公开方法上写 `#[tyle(cost = 100)]` 覆盖默认值。只注册 `.ty::<Arc<Window>>()` 不会授权方法。用 `Arc::<Window>::declaration()` 查看类型声明，用 `Window::tyle_methods()` 查看生成的 impl。脚本可以另写 impl 添加方法。运行 `cargo run -q -p tyle --example window` 查看[完整示例](../crates/tyle/examples/window.rs)。

用 `Window::binding_with(2, |name, cost| match name { "width" => Some(cost), _ => None })` 只允许 width。策略在注册时接收方法名和已应用属性的费用，返回最终费用或 None。拒绝的方法不会生成导入或绑定。

`host.sdk()?` 返回经过编译检查的 Tyle 声明文本，包含所选方法及其 Rust 行文档。可放入 [LSP 的 preludes 配置](TOOLING.md#宿主提供的类型声明)。声明文件不包含宿主授权。运行以下命令生成并检查示例 SDK。

```sh
cargo run -q -p tyle --example window -- --sdk > /tmp/window-sdk.tyl
cargo run -q -p tyle-cli -- check /tmp/window-sdk.tyl
```

## 可选 JIT 引擎

默认使用解释器。可信脚本中反复调用的数值入口可以单独选择 Cranelift，在依赖中启用 `tyle = { path = "../tyle/crates/tyle", features = ["jit-cranelift"] }`。

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = tyle::Host::new()
        .jit(tyle::jit::Cranelift, ["inc"])
        .load("pub fn inc(x:i64)->i64 { x + 1 }")?;
    assert!(app.jit_code_bytes("inc").is_some());
    assert_eq!(app.call::<i64>("inc", (41_i64,))?, 42);
    Ok(())
}
```

宿主在验证后编译指定的公开入口。重复名称只编译一次，再次配置 `.jit()` 会覆盖前一次选择。`Script` 的克隆共享机器码。未知名称、私有入口和后端编译错误会使加载失败。后端不支持的函数保留解释执行，`jit_code_bytes` 返回 `None`。执行期间的 Trap 直接返回，保留 fuel 和源码位置，不重试。

只有 `Script`、`Workspace` 和 `Session` 的同步 `call` 使用已编译入口。开启 profiling、异步调用、直接调用 VM 或 Callback 时仍走解释器。Cranelift 支持 i64、f64、bool 的算术、比较、取负、分支、循环和 i64 的按位与、或、异或、取反。入口可以直接调用可内联的短标量函数。内联保留每条指令的 fuel 与源码位置，宿主只给一帧时有调用的入口回退到 VM。原生栈和编译内存没有纳入 VM 预算，仅在 Linux x86-64 测试。详见[支持范围和基准](../experiments/jit/README.md)。

自定义引擎只需打开 `jit`，实现 `tyle::jit::Engine` 与 `tyle::jit::Executable`。引擎是可信宿主代码，必须自行维持解释器语义和计费，只接管无需 VM 堆和宿主授权的函数。返回 `Ok(None)` 可跳过不支持的入口。

## 直接传入 Rust trait 对象

```rust
#[tyle::export]
trait Widget {
    fn draw(&self, scale: i64) -> i64;
}

impl Widget for i64 {
    fn draw(&self, scale: i64) -> i64 { self.saturating_mul(scale) }
}

let script = tyle::Host::new()
    .export(WidgetBinding::binding(10))
    .compile("pub fn paint(w: WidgetAdapter) -> i64 { w.draw(2) }")?;
let widget = WidgetBinding::new(21_i64);
assert_eq!(script.call::<i64>("paint", (widget,), 1000)?, 42);
```

宏会收集方法签名依赖的派生类型。WidgetBinding 持有实现对象，克隆时共享同一个对象。同一 VM 中重复传入时复用仍然存活的 RustWidget 句柄，生成的 WidgetAdapter 可以传给脚本里的 Widget 接口。只有注册 binding 才会授权方法。若要使用借用对象或提前撤销句柄，使用底层 grant 和 HostPtr。

## 类型映射

| Rust | Tyle | 说明 |
| --- | --- | --- |
| bool、i8 至 i64、u8 至 u64、f32、f64 | 同名类型 | 无隐式转换 |
| usize、isize | usize、isize | 按 Rust 宿主指针宽度检查签名，使用对应的定宽 Value |
| () | void | 用于无返回值操作 |
| String、&str | str | 同步回调可借用输入，写入脚本时复制 |
| &[u8] | bytes | 任意二进制，和 Vec<u8> 区分 |
| `Vec<T>` | `Vec<T>` | 按元素转换 |
| `[T; N]` | `Array<T, N>` | 函数绑定检查元素类型和长度，按值复制 |
| Option<T>、Result<T,E> | 同名泛型 | 支持嵌套，Result 的 Err 与运行时 Trap 分离 |
| Arc<T> | T | 仅限实现 Opaque 的宿主类型。共享原分配，GC 或撤销释放堆持有的强引用 |
| 具名字段 struct、enum | 同名声明 | 用 `#[derive(tyle::Tyle)]`，引入 `use tyle::Tyle;` 后用 `T::declaration()` 生成声明 |
| Callback<A,R> | str | 以公开函数名注册事件，转换时检查签名 |

派生宏支持非泛型结构体和三种枚举变体。每个自定义类型的声明只拼接一次。字段、变体按声明顺序核对名称、类型和形状。拒绝递归派生结构，派生类型检查深度上限 32，一次检查最多进入 4096 个派生类型。

## 事件与异步

`#[tyle::export] fn on_click(save: tyle::Callback<(i64,), i64>) -> bool` 可接收脚本的 `on_click("save")`。脚本须声明 `pub fn save(x:i64)->i64`。宿主保存句柄，等 VM 归还后用 `save.call(&mut vm, (value,), fuel)` 触发。句柄持有模块，不持有 VM、寄存器或 GC 数据。可以在同一模块的另一实例中调用。模块重新编译后旧句柄返回 InvalidHandle。名称在注册时解析。宿主若只允许特定事件处理器，还应限制可选函数。

Rust 的 `#[tyle::export] async fn fetch(key:String)->String` 自动生成 `#[suspend] import fn`。脚本用普通调用语法，Rust 宿主用 `entry.call_async(&mut vm, args, fuel).await`。Future 和完成结果须满足 Send 与静态生命周期。入参应使用自有数据。宿主负责执行器，VM 负责把结果写回对应挂起点。驱动器消费脚本 yield，每次轮询最多处理 64 次调度步骤。丢弃未完成的调用会释放各挂起 Future 并回滚待提交动作。外部副作用无法回滚。

需要捕获连接池、客户端或授权上下文时，可在运行时注册闭包。下面的代码对应脚本声明 `#[suspend] import fn lookup(id:i64)->Result<str,str>;`。

```rust
let prefix = String::from("item");
module.register_async(&mut vm.runtime, "lookup", 10, move |id: i64| {
    let prefix = prefix.clone();
    async move {
        if id < 0 {
            Err(String::from("invalid id"))
        } else {
            Ok(format!("{prefix}-{id}"))
        }
    }
})?;
vm.runtime.link(&module)?;
```

注册时绑定模块身份。所有导入注册完成后，link 按实际使用的导入核对名称、挂起标记和签名。闭包支持 0 到 8 个自有参数，满足 `FnMut + Send + Sync + 'static`，返回的 Future 及其结果须满足 `Send + 'static`。闭包本身和 Future 的每次 poll 都不能阻塞。用 call_async 驱动入口，普通 call 在启动挂起请求前返回 WouldBlock。业务错误用 Result 返回。fuel 不限制网络等待和宿主分配，超时与大小限制由宿主负责。见 [Plico 异步 HTTP 示例](experiments/plico/UPDATES.md)。


同步入口遇到挂起导入会收到 WouldBlock。需要手动提交 RequestId 或观察中间 yield 的宿主使用现有 Task 协议。自动驱动器不处理手工 Pending 请求。挂起导入不能启用输入记录。以上桥接针对寄存器 VM。

## 保存带捕获的回调

用 `tyle::Closure<A, R>` 接收一等闭包。参数 A 是 Rust 元组，R 是结果。例如 `Closure<(i64,), String>` 对应 `fn(i64) -> str`，注册表使用无空格名称 `fn(i64)->str`。用 `#[tyle::export(trailing)]` 生成允许尾随显式闭包的同步导入。

```rust
use std::sync::Mutex;
use tyle::Closure;

static CLICK: Mutex<Option<Closure<(i64,), String>>> = Mutex::new(None);

#[tyle::export(trailing)]
fn button(title: &str, handler: Closure<(i64,), String>) {
    *CLICK.lock().unwrap() = Some(handler);
}
```

```tyl
pub fn setup(name: str) -> void {
    let text = name + "!";
    button("Open") [text] |n| {
        if n == 1 { return text; }
        return "skip";
    };
}
```

宿主把 `button::declaration()` 加入源码并调用 `button::grant`。setup 完成后可取出 handler，释放锁，再执行 `handler.call(&mut vm, (1,), 500)`。支持通过 call_async 驱动可挂起闭包。可以用 `let handler = vm.persist(handler)?;` 自动登记并在注销时 drop。若手动管理，每次 GC 都要把 `handler.root()` 加入根集合，例如 `vm.runtime.collect(&[handler.root()])`。仅克隆 Rust 句柄不会自动登记 GC 根。注销事件时释放句柄并停止保留根。跨堆、跨模块或环境被回收后调用会返回 InvalidHandle。回调中不要重入正在执行的 VM。参见[完整测试](../crates/tyle/tests/bindings.rs)。

## 宿主调用点

寄存器 VM 通过 `Runtime::grant_with_site` 注册带上下文的同步导入，回调额外接收 `tyle::vm::CallPath`。`sites()` 按根到宿主调用点的顺序迭代 `(function, instruction)`，在同一个已验证模块的多次执行中稳定。两个调用相同辅助函数的位置有不同的调用路径。路径只借用当前活动栈，宿主需要保存时自行复制或哈希。直接运行 Runtime、延迟清理以及当前 WASM 后端没有这个寄存器 VM 调用路径。

## 批量宿主命令

`Runtime::grant_batched` 为不需要即时返回值的命令提供有界队列。脚本仍调用普通的 `import fn ... -> void`，宿主注册时为命令指定标签。`begin_batch`、`finish_batch` 和相应的 `Task` API 允许一次消费整批命令。每条命令带有 `CallPath::fingerprint()` 的调用点身份和借用参数，参数在处理前由 VM 保持存活。同步宿主可直接在 `Module::with_schema_cache` 中处理批量转换，避免重复验证同一已验证模块的 Rust 类型结构。实际的 Diff 或外部副作用应在宿主成功消费批次后提交。

## 资源边界

宏展开、注册、Rust Future、转换缓冲区、Arc 对象和用户回调可以使用宿主分配器。VM 固定工作区不限制这些分配。为限制共享载荷重复展开，每次读出一个 Rust Vec 时对其嵌套 Vec 和 String 合计限制 16 MiB，独立 String 也受此限制。超过时返回 HeapLimit。该限制不覆盖整次请求、宿主对象或自定义转换。对大型输入应限制导入成本、数据规模与宿主运行时间。需要控制复制或使用预分配池时可直接使用 [VM 接口](RUNTIME.md)。

## Rust 错误

`Diagnostic`、`VerifyError`、`Trap`、`Failure` 和 `ReloadError` 使用 SNAFU 实现 `Display` 和 `std::error::Error`。宿主可用 `?` 传播错误，按 `Diagnostic.code` 或 `Failure.trap` 分类。字节区间左闭右开。VM 返回固定大小的 `Failure`，宿主在执行结束后按需格式化。

热重载错误的元组变体改为具名字段。匹配 `ReloadError::Execution { source }` 可取得 `Failure`，再通过 `source.trap` 判断原因。`Compile` 和 `Trap` 也用 `source` 字段，`Incompatible` 使用 `name` 字段。

## 逐元素计算与 XLA

启用 `jit-xla` 后，宿主可在 `extension::Compiler` 注册 `tyle::jit::xla::Xla { lanes: 4096 }`，通过 `Host::compile_with` 取得 `#[elementwise]` 的 StableHLO 产物。标量调用仍使用 VM，批量计算由宿主提交给 PJRT。详见 [XLA CPU 示例与限制](../experiments/xla/README.md)。

## 从 Rust 生成导出清单和 SDK

在 Tyle 仓库运行 `cargo build -p tyle-cli --features bindgen`。以下命令中的 `tyle` 指该构建产物。宿主和 VM 无需依赖 tyle-bindgen。

在宿主中用 `#[tyle::export]` 标记要开放的函数、trait 或具体类型的固有 impl。执行以下命令生成 Rust 清单。

```sh
tyle bindgen rust src/main.rs -o src/exports.rs
```

对标记的 trait，例如 `Measure`，清单调用 `MeasureBinding::binding(cost)`。生成的 SDK 在 `interface Measure` 中省略接收者，在 `impl MeasureAdapter` 中保留 `self`。宿主通过 `MeasureBinding::new(value)` 传入 Rust 实例。

在入口文件中引入清单。导出费用和实际授权由宿主决定。下面的例子选择清单中的全部能力，适合受信任的脚本。需要隔离权限时，分别扫描不同的接口模块，或用回调筛选。

```rust
include!("exports.rs");

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = tyle::Host::new().exports(tyle_bindings(10));
    if std::env::args().nth(1).as_deref() == Some("--tyle-sdk") {
        print!("{}", host.sdk()?);
        return Ok(());
    }
    // 使用 host 加载脚本。
    Ok(())
}
```

编译宿主后，导出当前目标和 feature 组合的声明。仅对可信宿主运行 `sdk`，它会以 `--tyle-sdk` 启动指定程序，读取 stdout，并在写入前编译检查。日志应写入 stderr。配置 LSP 的 prelude 时使用生成的 .tyl 文件。

```sh
cargo build
tyle bindgen sdk target/debug/my-host -o host.tyl
tyle bindgen rust src/main.rs -o src/exports.rs --check
tyle bindgen sdk target/debug/my-host -o host.tyl --check
```

两处检查分别覆盖导出项增删和编译后的签名变化。修改参数、类型或默认值后，先重新构建宿主。CI 应同时运行两项检查。生成器拒绝覆盖没有对应生成标记的文件。

扫描从 crate 根文件开始，遍历内联模块和常规的 `mod name;`，保留显式 `#[cfg]`。所有分支的模块源文件都要存在。请使用精确的 `#[tyle::export]` 路径。扫描器不展开宏、解析别名或跟踪 include!，不支持模块上的 path 和 cfg_attr。生成文件必须能访问导出路径。已在入口统一重导出时可用 `--flat`。默认输出调用宏生成的 binding 工厂，Rust 负责验证类型。链式调用示例见 [host.rs](../crates/bindgen/tests/host.rs)。

自定义宿主可以用 `--callback imports` 生成 `imports! { path, ... }`，回调需要处理每项前的 cfg 属性。配合 `--attribute my_crate::widget` 可以为自定义控件生成清单，具体参数转换和注册由宿主宏负责。
