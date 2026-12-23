# C AOT 实验后端

原生构建只适用于可信代码。编译器读取与 VM 相同的已验证寄存器 IR，把可达函数生成为 C11 函数。生成代码包含运行时和 STC，链接时无需 Rust、Tyle VM 或 Cranelift。默认 CLI 不含 C 后端。

## 构建可执行程序

在仓库根目录运行。直接构建使用 PATH 中的 Zig，本机验证版本 0.17.1。

```sh
cargo build --release --locked -p tyle-cli --features aot
tyle=target/release/tyle
"$tyle" aot examples/sum.tyl -o target/sum
target/sum
```

输出 `45`。省略 `-o` 时把完整 C 源码写入 stdout。可以交给支持溢出检查内建函数的 GCC、Clang 或 Zig CC。生成器使用数字 ID 和转义字节串，脚本名称不会成为 C 标识符。

```sh
"$tyle" aot examples/containers.tyl > target/containers.c
cc -std=c11 -O2 -ffp-contract=off target/containers.c -lm -o target/containers
target/containers
zig cc -target aarch64-linux-musl -O2 -ffp-contract=off target/containers.c -o target/containers-arm64
```

## Zig CC 交叉编译

```sh
"$tyle" aot --target aarch64-linux-musl examples/isolate.tyl -o target/isolate-arm64
"$tyle" aot --target x86-linux-musl examples/isolate.tyl -o target/isolate-x86
"$tyle" aot --target x86_64-windows-gnu examples/isolate.tyl -o target/isolate.exe
```

`--target` 配合 `-o` 使用，三元组传给 Zig CC。编译器在类型检查前确定 usize、isize 的位宽，生成的 C 还会检查实际指针宽度。无目标参数时默认本机。手动导出单文件 C 时可指定 `--pointer-width 32` 或 `--pointer-width 64`。不要启用 fast-math。

直接构建采用 `zig cc -O2 -g0 -std=c11 -ffp-contract=off`。运行时单独编译。超过 16 个可达函数时，入口与函数体分开，函数按顺序分为最多 12 批，由 Zig 并行编译和缓存对象。前端每次仍处理完整模块。函数编号和源位置变化可能使后续批次失效。分批会限制跨文件内联，本次没有评估对运行效率的影响。

生成的 C 文件按内容缓存。可用 `TYLE_AOT_CACHE` 指定私有绝对目录。默认使用 XDG 缓存目录、LOCALAPPDATA 或 `~/.cache` 下的 `tyle/aot`。缓存可能含脚本字面量，目前没有自动淘汰。停止构建后可以删除该目录，Zig 自身的缓存独立管理。

### 构建耗时

Linux x86_64，Core Ultra 9 285K，Rust 1.100.1 release，Zig 0.17.1，Go 1.27.4，PATH 直接指向工具链。测试程序从 main 依次调用 N 个整数加法函数并输出结果。每次启动新进程，包含链接，执行和验证产物耗时另计。使用已有工具链缓存，每行新建工作目录和 Tyle 源码缓存。首次为单次观测，修改 main 同位数常量及无改动重建各取 9 次中位数。单位为毫秒。

| Linux 目标 | N | 编译器 | 首次 | 修改 | 无改动 |
|---|---:|---|---:|---:|---:|
| amd64 | 3 | Tyle | 168.0 | 70.8 | 23.8 |
| amd64 | 3 | Go | 78.0 | 83.9 | 25.6 |
| amd64 | 100 | Tyle | 173.1 | 100.1 | 27.6 |
| amd64 | 100 | Go | 89.0 | 88.7 | 26.3 |
| arm64 | 3 | Tyle | 164.0 | 65.5 | 23.7 |
| arm64 | 3 | Go | 84.1 | 84.4 | 25.4 |
| arm64 | 100 | Tyle | 165.8 | 98.9 | 26.5 |
| arm64 | 100 | Go | 92.2 | 91.1 | 25.9 |

旧版通过 stdin 编译单文件 C，amd64 修改耗时分别为 107.5 和 298.8 毫秒。小程序首次构建原为 116.8 毫秒，拆分后需额外编译独立运行时。Go 使用 CGO_ENABLED=0，Tyle ARM64 使用 musl。本机核对输出，ARM64 核对 ELF 架构。这个测试没有覆盖大型多包工程、全冷工具链或 C 依赖构建。

```sh
python3 scripts/aot-build.py --rounds 9
```

可用 `--before PATH` 额外测量本机旧版 CLI。

## 输出与重定向

`tyle aot examples/output.tyl -o target/output` 生成的独立程序通过 libc 按 UTF-8 字节长度写入并刷新 stdout 和 stderr，保留内嵌 NUL。写入或刷新报告失败时触发 T015。和其他原生程序一样，管道断开时还受系统 SIGPIPE 行为影响。void 入口不会打印额外的返回值。

使用 `--rust-out` 或 Cargo 构建时，输出通过生成的 Host trait 交给应用。只有实际用到的函数需要实现。参数是原始文本，宿主负责换行。例如只用到 println 时，宿主可将整行追加到日志缓冲区。

```rust
struct Log(String);
impl panel::Host for Log {
    fn println(&mut self, text: &str) -> Result<(), String> {
        self.0.push_str(text);
        self.0.push('\n');
        Ok(())
    }
}
```

## Rust 双向调用

[编辑器示例](../examples/aot-rust)是独立的 Cargo 项目。准备好 Rust 和 Zig 后，在仓库根目录运行下面的命令，预期输出 `Editor: 深色`。

```sh
cargo run --locked --manifest-path examples/aot-rust/Cargo.toml
```

### 用 Cargo 构建

将 [tyle-build](../crates/build) 放到构建依赖中。示例使用仓库内的相对路径，其他项目按实际源码位置修改。编译器在构建脚本中运行，不要求预装 tyle 命令，也不会成为最终程序的运行依赖。

```toml
[build-dependencies]
tyle-build = { path = "../../crates/build" }
```

默认可用 `tyle_build::compile("panel.tyl")` 自动生成边界类型。编辑器的 [build.rs](../examples/aot-rust/build.rs) 还指定了应用自己的设置类型。

```rust
fn main() -> std::io::Result<()> {
    tyle_build::Builder::new("panel")
        .rust_type("Settings", "crate::model::Preferences")
        .compile("panel.tyl")
}
```

在 Rust 项目中加载生成的绑定。

```rust
mod panel {
    include!(concat!(env!("OUT_DIR"), "/panel.rs"));
}
```

构建脚本把模块编译为位置无关的目标文件，用 `zig ar` 打包为静态库并通知 Cargo 链接。在 Rust 库中嵌入脚本时，原生代码会随 rlib 一起传给下游程序。可用 `scripts/test-aot-cargo.sh` 离线测试下游链接、增量重建与错误恢复。

`compile` 还接受包含 tyle.toml 的项目目录。Cargo 递归监视该目录，建议把 Tyle 项目放在单独的子目录中，让 target 和其他构建输出留在目录外。Git 依赖须先用 `tyle fetch` 准备锁文件与快照，构建脚本只读取本地文件。对多个模块重复调用编译函数时，请给每个模块使用不同的输出名。下面的写法选择入口、设置每次调用的 fuel，并将绑定写入 `OUT_DIR/settings.rs`。

```rust
tyle_build::Builder::new("settings")
    .export("load")
    .export("save")
    .fuel(2_000_000)
    .compile("ui")?;
```

默认使用 PATH 中的 zig，可用 `TYLE_ZIG` 指向具体的 Zig 可执行文件。构建脚本根据 Cargo TARGET 选择 Zig 目标，覆盖常见 Linux GNU、musl、macOS 和 Windows 目标。可通过 `TYLE_TARGET` 显式设置 Zig 三元组，指针宽度必须与 Cargo 一致。最终链接需要对应的 Rust 标准库和链接器。以下示例从 Linux x86-64 构建，ARM64 示例使用 cargo-zigbuild。

```sh
cargo zigbuild --locked --manifest-path examples/aot-rust/Cargo.toml --target aarch64-unknown-linux-gnu
CARGO_TARGET_I686_UNKNOWN_LINUX_MUSL_LINKER=rust-lld cargo build --locked --manifest-path examples/aot-rust/Cargo.toml --target i686-unknown-linux-musl
```

### 同一模块调用 Rust 和 C

[SQLite 示例的 Rust 宿主](../examples/aot-sqlite/src/main.rs) 从 Rust 调用 [report.tyl](../examples/aot-sqlite/report.tyl)。Tyle 用 C 适配器查询内存数据库，调用 Rust 的 `record` 将结果写入宿主，最后返回总和。安装 Zig 和 SQLite 开发包后，在仓库根目录运行下面的命令，预期输出 `42`。

```sh
cargo run --locked --manifest-path examples/aot-sqlite/Cargo.toml
```

在 [build.rs](../examples/aot-sqlite/build.rs) 指定可信的 [C 绑定清单](../examples/aot-sqlite/bindings.toml)。

```rust
tyle_build::Builder::new("report")
    .ffi("bindings.toml")
    .compile("report.tyl")?;
```

- 清单中列出的同步导入直接调用 C。其余可达的宿主函数生成 Rust `Host` 方法。示例中 Rust 只实现 `record`，调用 `report::version()` 无需传入宿主，调用 `report::report(&mut ledger)` 时才需要。
- `#[suspend]` 和 select 中的异步请求由 Rust 处理，映射到 C 会报 E410。同步 C 函数会阻塞当前线程。允许通过 defer 调用返回 void 的 C 函数，正常退出、Trap 和取消时都会执行清理。C 代码须遵守下文的借用和线程安全约定。
- Cargo 将清单中的 C 源文件分别编译并随模块归档，向最终链接器传递库目录和库名。修改清单、C 源文件或 Zig 记录的非系统头文件会触发重建。交叉编译须另行提供目标平台的头文件和库。

也可手动生成 Rust 绑定和单个目标文件。以下命令在 Linux 上验证过。清单含 C 源文件时需要链接器支持 `-r`，外部库由最终链接步骤提供。

```sh
target/release/tyle aot examples/aot-sqlite/report.tyl \
  --ffi examples/aot-sqlite/bindings.toml --rust-out target/report.rs -o target/report.o
OUT_DIR="$PWD/target" rustc --edition=2024 examples/aot-sqlite/src/main.rs \
  -C link-arg=target/report.o -C link-arg=-lsqlite3 -o target/report
target/report
```

### 手动生成绑定

也可以用 CLI 单独生成 Rust 与目标文件，再由宿主构建系统负责链接。

```sh
cargo build --release --locked -p tyle-cli --features aot
target/release/tyle aot examples/aot-rust/panel.tyl --rust-type Settings=crate::model::Preferences --rust-out target/panel.rs -o target/panel.o
```

Tyle 用 `pub fn` 导出函数，用普通 `import fn` 声明需要的同步服务。

```tyl
import fn lookup(key: str) -> str;

pub fn title(key: str) -> str {
    "Editor: " + lookup(key)
}

pub fn scale(n: i64, divisor: i64) -> i64 {
    n / divisor
}
```

Rust 在模块内 `include!` 生成文件，实现该模块的 `Host` trait。下面的片段对应上面的两个导出。完整示例还演示了设置变更、业务错误、bytes、void 和异步回调。

```rust
mod panel {
    include!(concat!(env!("OUT_DIR"), "/panel.rs"));
}

struct Editor;
impl panel::Host for Editor {
    fn lookup(&mut self, key: &str) -> Result<String, String> {
        match key {
            "theme" => Ok("深色".into()),
            _ => Err(format!("unknown setting {key}")),
        }
    }
}

fn main() -> Result<(), panel::Error> {
    let mut editor = Editor;
    println!("{}", panel::title(&mut editor, "theme")?);
    assert_eq!(panel::scale(84, 2)?, 42);
    Ok(())
}
```

- 默认导出所有公开函数。可重复传入 `--export title` 等选项，只生成选中入口及其依赖。此模式不执行脚本 main。沿函数调用和 task 边传播宿主依赖，只有可能回调 Rust 的导出需要 `&mut dyn Host`。不使用全局宿主注册表。
- 整数保留宽度和符号，f32、f64 按位传递，bool 对应 bool。str、bytes 参数分别为 `&str`、`&[u8]`，返回值为 `String`、`Vec<u8>`。void 返回 `()`。借用只在同步调用期间有效，跨堆数据会复制。可包含零字节。
- 模块级函数每次调用创建独立的 Isolate，执行结束或失败后释放堆。需要持续状态时放在 Rust 宿主中。Trap 返回 `Error { message, offset }`，位置是 Tyle 字节偏移。Rust 回调的 Err 和可展开 panic 在返回 C 后转为 T015。panic=abort、无效指针、宿主进程崩溃和死循环无法恢复。脚本 fuel 不限制宿主执行时间。
- 生成代码内部使用 unsafe FFI。符号摘要包含模块内容和模块名。Cargo 还纳入包名和版本，允许多个依赖分别编译同名模块。手动链接时为各模块使用不同的 `--rust-out` 文件名，目录不参与区分。请配套生成和链接 Rust 与原生文件。宿主自行定义的外部 C 符号仍须避免重名。
- `--rust-out` 与 `--route` 互斥，可和 `--ffi` 同用。省略 `-o` 时输出可单独编译的 C 源文件到 stdout。手动交叉编译时通过 `--target` 指定与 Rust 目标兼容的 Zig 三元组。

### Rust 构建规则宿主

[构建规则](../examples/rule.tyl)可在 VM 和 AOT 中共用。[Rust 宿主](../examples/aot-rule.rs)先用空输入检查缺失分支，再复用同一个 Isolate 提供头文件目录。运行后输出 `compile sdk/include/input.cpp`，宿主自行决定如何处理动作。

```sh
cargo build --release --locked -p tyle-cli --features aot
target/release/tyle aot examples/rule.tyl --rust-out target/rule.rs -o target/rule.o
OUT_DIR="$PWD/target" rustc --edition=2024 examples/aot-rule.rs -C link-arg=target/rule.o -o target/rule-host
target/rule-host
```

生成器沿调用和 task 依赖推导每个入口的权限。Rust 参数按 `&mut dyn Host`、`&Providers`、`&mut Vec<Action>` 和脚本实参排列，未用到的权限参数省略。例如这里调用 `isolate.build(&providers, &mut actions)`，无需实现 Host。

- `dep::get(CppInfo)` 对应 `Providers.cpp_info: Option<types::CppInfo>`。传入 Providers 授权读取，字段为 None 时脚本收到 `Err("provider absent")`。每种类型在首次读取时复制到当前调用的堆中，任务共享查询结果，下一次调用重新读取。
- `build::action(name, input)` 暂存两个字符串。每条合计最多 4096 个 UTF-8 字节，列表含已有记录最多 1024 条，超限触发 T009。脚本不能直接执行动作。
- 整个任务组完成且返回值转换成功后才追加到列表。Trap、宿主错误或取消 Future 会丢弃本次记录。脚本的 `Result::Err` 属于正常返回，仍会追加。若业务错误也要放弃动作，可为每次调用传入空列表，在外层和内层都成功后再消费。普通 Rust 回调产生的外部副作用无法回滚。

### 异步宿主与 Isolate 复用

[设置面板](../examples/aot-rust/panel.tyl)用 `#[suspend]` 声明异步能力。导出函数沿调用图和 task 传播挂起效果。同步导出依然是普通 Rust 函数。

```tyl
#[suspend] import fn preview(settings: Settings) -> str;

pub fn preview_label(settings: Settings) -> str {
    "Preview: " + preview(settings)
}
```

生成的 Host 方法接收拥有所有权的参数。包括顶层 str 和 bytes，分别映射为 String 和 Vec<u8>。返回的 `HostFuture<T>` 是本地、装箱、'static 的 Future，输出 `Result<T, String>`。方法可以在创建 Future 时读取宿主状态，Future 只持有自己需要的数据。下面使用立即就绪的请求，[完整示例](../examples/aot-rust/src/main.rs)在工作线程生成预览并唤醒调用方。

```rust
fn preview(&mut self, settings: Settings) -> panel::HostFuture<String> {
    Box::pin(async move { Ok(settings.theme) })
}
```

在宿主的本地执行器中等待导出函数。生成的 Future 没有 Send 保证。Tokio 可使用 LocalSet。工作线程只能接收可安全传递的 Rust 数据。

```rust
let mut isolate = panel::Isolate::default();
let label = isolate.preview_label(&mut editor, settings).await?;
let value = isolate.scale(84, 2)?;
```

- 同一个 Isolate 的调用需要独占可变借用。它保留原生调度器的分配，每次调用重新初始化 fuel、帧、堆、句柄表和轮询顺序。挂起时只保存显式帧和等待请求。每次 poll 在 C 中建立新的错误返回点。
- 单次调用等待整组任务。某个请求挂起后其他就绪任务可以继续执行。没有可运行任务时由宿主的 Waker 唤醒。脚本中的同步计算仍受 fuel 限制，宿主需要为外部操作另设超时。
- `select` 按源码顺序登记，轮换同一位置的轮询起点，允许 else。未选中的临时请求会被取消，具名请求可继续使用。重复消费触发 T011。脚本或宿主失败时释放整组任务。丢弃 Rust Future 取消未完成调用，已经发生的外部副作用不会回滚。
- `defer` 仅接受同步 void 导入，最多四个参数，全组最多 16 个登记项。捕获值保留为 GC 根。正常退出时按当前帧的作用域逆序执行。Trap 或取消时在释放堆前逆序尝试所有剩余清理。保留首个错误，取消时没有返回错误的通道。

这些行为适用于 `--rust-out`。可用 `cargo test --locked -p tyle-cli --features aot --test aot rust_async` 运行[多任务及取消测试](../crates/cli/tests/fixtures/aot/async.rs)。

### 复用 Rust 应用类型

如果两个脚本共用编辑器设置或事件，可用 `Builder::rust_type` 将各自的 Tyle 类型绑定到同一个 Rust 类型。[编辑器示例](../examples/aot-rust/src/main.rs)把 Tyle 的 `Settings` 绑定到应用自己的 `Preferences`。

```rust
pub mod model {
    #[derive(Clone, Debug, PartialEq)]
    pub struct Preferences {
        pub theme: String,
        pub font_size: Option<u8>,
    }
}
```

`panel::types::Settings` 直接重导出 `crate::model::Preferences`。Rust 可以把一个脚本返回的设置直接传给另一个使用相同映射的脚本。映射也适用于导入参数、异步返回值和嵌套字段。每个 Isolate 仍按字段复制数据，Rust 内存布局无需与 C 一致。

- 每个映射使用一个实际出现在导出或可达导入签名中的具体 Tyle 类型名。未使用、重复或路径不合法的映射报 E410。CLI 可重复传入 `--rust-type`，库 API 对应 `Native::compile_with_types`。
- 路径采用 `crate::model::Name` 形式，分段使用 ASCII 标识符。外部依赖中的类型可先在应用中公开重导出。结构体和枚举必须公开，字段和变体按名称和载荷匹配。命名字段和变体声明的顺序可不同。生成的构造和模式匹配由 rustc 检查。若类型嵌入自动派生的结构体或枚举，还需实现对应的 Clone、Debug、PartialEq。
- 对 `opaque Window;` 可指定 `.rust_type("Window", "crate::ui::Surface")`。宿主传递 `Arc<crate::ui::Surface>`，相同对象在单次调用中保留身份。路径指向对象本身，无需再包一层 Arc。

### Rust 复合类型

Rust 调用 Tyle 导出时，顶层 `Vec<T>` 和 `Map<K,V>` 参数分别接受 `impl AsRef<[T]>` 和 `impl AsRef<[(K,V)]>`。可以直接传入 Vec、数组或借用的切片，例如 `panel::process(&items[start..end])`。若直接传入迭代器的 collect 结果，请明确写 `collect::<Vec<_>>()`。这样可以省去 Rust 侧额外的克隆。编码和跨堆复制仍然存在，返回值、嵌套字段和 Host 方法继续使用下表中的类型。

生成器沿已选导出和可达导入的签名收集类型。只会生成边界需要的声明。结构体和枚举在生成模块的 `types` 下，宿主可访问传递的所有字段。跨边界时只复制当前枚举变体的载荷。请用专门的数据类型控制向宿主公开的内容。

| Tyle | Rust |
|---|---|
| `Settings`、`Edit` | `panel::types::Settings`、`panel::types::Edit` |
| `Option<T>`、`Result<T,E>` | 标准库同名类型 |
| `Page<str>`、`Reply<Page<str>>` | 具体类型 `types::Page__str`、`types::Reply__Page__str` |
| `&mut T` | `std::rc::Rc<std::cell::RefCell<T>>`，要求 T 是 Sendable 数据 |
| `Vec<T>`、`Array<T,N>` | `Vec<T>`、`[T; N]` |
| `Map<K,V>` | `Vec<(K,V)>`，保留顺序，拒绝重复键 |
| 复合类型内的 `str`、`bytes` | `String`、`Vec<u8>` |
| `atom` | 同步入参为 `&str`，返回值、异步宿主入参和复合字段为 `String` |
| `type` | 当前生成模块的 `TypeValue` |
| `opaque Window;` | `Arc<crate::Window>` |
| `interface Widget` | `types::Widget` 枚举，每个实现类型对应一个变体 |
| `fn(i64) -> i64` | `callbacks::Callback__i64__to__i64` |

当导出或导入签名包含 `type` 时，Rust 可通过 `panel::TypeValue::from_name("i64")` 查找类型，名称不存在或有歧义时返回 None。`value.name()` 返回静态名称。每个生成模块有独立的 Rust 类型，不能直接将另一模块的值传入。名称表也包含模块内的私有类型。类型值允许只读反射，无法据此调用私有函数或访问宿主对象。参见[双向类型和 atom 测试](../crates/cli/tests/aot.rs)。

例如[设置面板](../examples/aot-rust/panel.tyl)的 `update` 返回 `Result<Settings, str>`。Rust 调用返回 `Result<Result<Settings, String>, panel::Error>`。外层表示调用是否正常结束，内层是业务结果。宿主可以拒绝过小的字体，同时允许继续执行脚本。

```rust
use panel::types::{Edit, Settings};

let change = Edit::Apply(Settings {
    theme: "night".into(),
    font_size: Some(4),
});
let result = panel::update(&mut editor, change)?;
assert_eq!(result, Err("font too small".into()));
```

使用 opaque 时，Rust 宿主在 crate 根定义或重新导出同名类型。`impl Window { import fn width(self) -> i64; }` 对应 `Host::window_width(&mut self, window: Arc<crate::Window>) -> Result<i64, String>`。每次调用按类型维护独立的对象表，按 Arc 分配地址去重。脚本只收到表内索引。Rust 持有强引用直到该次调用结束，返回给 Rust 的 Arc 可继续持有对象。opaque 仍不能通过 Isolate 消息传递。

### 泛型与树形数据

编译器为每个实际使用的结构体和枚举特化生成独立声明。名称中的左尖括号与逗号转成双下划线，右尖括号和空格省略。例如 `Page<i64>` 和 `Page<str>` 是两个不同的 Rust 类型。两个声明映射到同一个名字时，生成器报告 E410。标准库 Option、Result 和容器保留上表的映射。

支持通过 Vec 或 Map 间接递归的类型，例如 `struct Node { key: str, children: Vec<Node> }`。[菜单树测试](../crates/cli/tests/fixtures/aot/tree.tyl)和 [Rust 调用方](../crates/cli/tests/fixtures/aot/tree.rs)展示 JSON 导入、修改和返回。跨语言时按值展开，每组转换最多 65,536 个字段与集合元素，解码另有 64 MiB 的文本与动态集合容量预算。生成绑定时类型展开深度限制为 32，运行时每条嵌套路径最多 64 层复合值，Node 和 children 各占一层。过深的值返回 T009，Isolate 仍可复用。宿主自行构造极深的 Rust 树时，需另行考虑 Rust 自身的析构栈深。

### 在 Rust 与 Tyle 之间共享 Ref

C AOT 支持脚本内的只读和可写引用、字段和数组元素取址。Rust AOT 边界仅支持整值 `&mut T`。同一模块中，涉及 Rust 绑定的引用特化使用 Rc 存储，无法表示字段、元素或只读视图，编译器会拒绝这类转换。需要将字段地址传给 Rust 时可使用 VM 的 `Heap::read_ref` 和 `Heap::write_ref`。

[编辑器示例](../examples/aot-rust/src/main.rs)由 Rust 持有当前设置。Tyle 的 `apply_edit` 先调用宿主持久化，成功后才调用 `current.set(saved)`。传入同一个 Rc 的多个克隆会访问同一份数据。执行期间已发生的修改在 Trap、业务错误或取消后仍然有效。需要事务语义时请像示例一样把修改放在所有可能失败的步骤之后。

```rust
let current = std::rc::Rc::new(std::cell::RefCell::new(settings));
let saved = isolate.apply_edit(&mut editor, current.clone(), edit)?;
```

- 出现在 Rust 边界的 Ref 特化通过本次调用的句柄表访问，包括 Tyle 创建的同型 Ref。其余 Ref 继续用原生堆。每次外层调用最多保留 65,536 个不同的 Rust Ref 和 Arc 句柄，退出或取消时释放表内引用。宿主保留的 Rc 可以在下次调用时继续使用。
- `get()` 返回快照，`set()` 替换内容。避免持有 RefCell 的借用调用可能冲突的操作。借用冲突返回带说明的 T015。Ref 本身仅限本线程，不允许通过 Isolate 消息传递。载荷要求 Sendable，禁止嵌套 Ref、闭包或 opaque 句柄。
- 去重和删除按扫描长度预扣 fuel。通过脚本创建、写入或追加到共享 Ref 的 Rust 载荷每次调用累计估算上限 64 MiB。该预算不包含宿主已有数据、分配器开销及 Rust 回调自主分配的内存。参见[借用、别名和取消测试](../crates/cli/tests/fixtures/aot/cell.rs)。

### 接口与 Rust 对象

Tyle 在编译时已知接口的全部实现。生成的 Rust 枚举保留具体类型，例如 [Widget 示例](../crates/cli/tests/fixtures/aot/widgets.tyl)同时接受脚本定义的 Label 和 Rust 提供的 Window。

```rust
use widgets::types::{Label, Widget};

let items = vec![
    Widget::Label(Label { width: 4 }),
    Widget::Window(window.clone()),
];
let width = isolate.measure(&mut app, items)?;
```

Window 通过 `opaque Window` 和 `impl Window { import fn ... }` 加入模块。由 [Rust 宿主](../crates/cli/tests/fixtures/aot/widgets.rs)实现对应的 Host 方法。将 Widget 转为父接口 Draw 后，Rust 收到的 `Draw::Window` 仍指向同一个 Arc。接口无法动态追加实现。没有具体实现或某个实现不支持跨语言转换时，生成绑定报告 E410。

### 可保存的事件回调

[编辑器](../examples/aot-rust/panel.tyl)把共享设置捕获到闭包中。Rust 保存这个返回值，在后续事件中调用它。

```tyl
pub fn on_apply(current: &mut Settings) -> fn(Edit) -> Result<Settings, str> {
    [current] |edit| apply_edit(current, edit)
}
```

```rust
let on_apply = panel::on_apply(current.clone())?;
let saved = on_apply.call_in(&mut isolate, &mut editor, edit)?;
```

- `call` 使用新的 Isolate，`call_in` 借用已有的空闲 Isolate。每次进入脚本都重新设置 fuel 和工作区。回调不保存 C 栈或堆地址。普通捕获按值转换，Ref 和 opaque 保留原来的对象身份。回调使用 Rc，限当前线程使用。
- 如果签名相同的任一闭包需要宿主、Providers 或动作列表，该签名的调用方法会要求对应参数。涉及挂起操作时使用 `.await`，取消和清理规则与普通异步导出相同。即使使用 `--export` 只选择工厂函数，返回的闭包仍能调用。生成器会保留该签名的所有分发分支，因此相关的捕获类型也必须支持转换。
- 宿主导入可以接收、保存或返回回调。当前调用期间再次触发脚本时，需使用独立的 Isolate。宿主负责限制跨调用递归与总执行时间。Rust 侧自行构造的 Rc 循环引用需由宿主打破。

反向传递时，在 Rust 用 `new` 包装同步的 `'static` 函数。参数为拥有所有权的 Rust 值，返回 `Result<T, String>`。Rust 返回 Err 或发生可展开 panic 时，脚本调用返回 T015。异步 Rust 操作仍通过 `#[suspend] import fn` 声明。

```rust
use events::callbacks::Callback__i64__to__i64 as Click;

let twice = Click::new(|n| n.checked_mul(2).ok_or_else(|| "overflow".into()));
let value = events::apply(twice, 21)?;
assert_eq!(value, 42);
```

可运行 `cargo test --locked -p tyle-cli --features aot --test aot rust_callback` 验证[闭包脚本](../crates/cli/tests/fixtures/aot/events.tyl)和 [Rust 调用方](../crates/cli/tests/fixtures/aot/events.rs)。

## JSON 配置与只读反射

[设置面板](../examples/aot-rust/panel.tyl)导出了 `load_settings` 和 `save_settings`。宿主保留文件访问权限，脚本只处理内容。在 Rust 端可以直接使用生成的数据类型。

```rust
let settings = panel::load_settings(r#"{"fontSize":16}"#)?.unwrap();
assert_eq!(settings.theme, "system");
let text = panel::save_settings(settings)?.unwrap();
assert_eq!(text, r#"{"theme":"system","fontSize":16}"#);
```

AOT 根据可达的 `json::decode` 和 `json::encode` 调用生成类型表。未调用 JSON 的模块不包含解析器和编码器。支持数字、bool、UTF-8 字符串、结构体、枚举、Option、元组、定长数组、Vec 和字符串键 Map。字段规则与[语言约定](../LANGUAGE.md#json-解码)共用编译器元数据。字段重命名同时作用于读写，缺失值可以使用显式的 JSON 默认值。编译器在解码成功后调用纯函数校验。多余、缺失的必填字段和解转义后的重复键返回 Err。

解析直接构造 Isolate 中的值。编码先计算输出长度，再按需分配。嵌套深度超过 48 触发 HeapLimit。临时字符串与无效输入已分配的值由后续 GC 回收。浮点十进制转换使用目标平台 C 库，极端舍入时文本可能与 VM 不同。

`type_info(t).fields`、`.variants` 和 `.methods` 在编译时生成被查询的描述表，运行时按类型值选择。描述可能包含私有名称，不授予宿主调用权限。

Linux 可运行 `./scripts/test-aot-json.sh`。脚本需要 Python 3 和支持 ASan、UBSan 的 cc。它对一组嵌套结构、枚举和数值进行确定性输入变异，检查成功解码后的再次往返。覆盖面限于该组类型，不能证明原生代码可安全执行不可信脚本。

## 直接调用 C 库

[SQLite 示例](../examples/aot-sqlite) 使用系统 SQLite 开发包。Tyle 直接调用版本查询函数，再通过一个 C 适配器执行内存数据库查询。查询结果和 SQLite 状态码分别通过 Ok 和 Err 返回。

```sh
target/release/tyle aot examples/aot-sqlite/main.tyl --ffi examples/aot-sqlite/bindings.toml -o target/query
target/query
```

预期输出 `42`。只有显式指定的可信 TOML 文件可以提供本机链接配置。脚本内的 `import fn` 本身不授权任何库。清单的 `[imports]` 将完整导入名映射到 C 符号。顶层 `headers` 为头文件名称，`sources`、`include_dirs` 和 `library_dirs` 相对清单目录解析，`libraries` 提供链接库名。手工导出 C 时需要自行传递头文件搜索路径和链接选项。

C11 的 `_Generic` 和 `_Static_assert` 检查头文件原型。整数对应 stdint.h 中的定宽类型，浮点对应 float 和 double。bool 和 void 直接映射。字符串和字节串使用 [tyle_aot.h](../crates/build/src/aot/tyle_aot.h) 的 TyleStr 和 TyleBytes 只读视图，长度按字节计，无终止符约定。传入视图不得保留。返回缓冲区必须在运行时复制完成前有效。运行时验证 str 的 UTF-8 和非空长度下的空指针。宿主负责底层地址、长度、生命周期、线程安全及真实库 ABI，禁止跨边界抛出异常。

### C 库拥有的资源句柄

[SQLite 示例](../examples/aot-sqlite/main.tyl) 在同一次调用中复用一个连接，依次建表、写入、检查变更行数、读取总和。脚本声明名义类型，可以保存、传递和比较句柄。脚本没有地址、解引用和手动释放操作。

```tyl
opaque Database;
import fn open_db() -> Result<Database, i32>;
import fn changes(db: Database) -> i32;
```

宿主在[可信清单](../examples/aot-sqlite/bindings.toml)中指定 C 对象类型及析构函数。以下节选的 `open_memory` 由 [C 适配器](../examples/aot-sqlite/query.c) 提供。它负责处理 sqlite3_open 的输出参数和失败时的部分初始化。

```toml
[imports]
open_db = "open_memory"
changes = "sqlite3_changes"

[handles.Database]
name = "sqlite3"
drop = "sqlite3_close_v2"
```

| 边界 | 契约 |
|---|---|
| C 返回值 | `name` 填 typedef 名或 `struct Name`，生成器补上指针。每个非空返回值都转交一份可独立释放的所有权。非空签名收到 NULL 触发 T015。禁止返回借用指针或把同一份所有权转交两次。 |
| C 参数 | 同步借用 `T *`。不得释放、保存借用或使其他别名失效。脚本复制句柄保留身份，两次获取得到两个独立句柄。 |
| 释放 | 由 GC 或调用清理释放。析构函数签名为 `void(T *)` 或 `int(T *)`，返回码被忽略。它必须完成清理，不能重入、抛异常或依赖其他句柄的释放顺序。禁止把同一个析构符号列入 imports。 |
| 隔离 | 允许在 C 函数签名中直接使用，也可使用下文的 Option 和 Result 包装。在脚本内部可放入结构体或容器。禁止通过消息、Rust 导出与回调或 C 按值结构体转交指针。如需 Rust 持有对象，请使用 Rust 的 Arc 绑定。 |

生成器在调用获取函数前预分配句柄。挂起的帧和待执行的 defer 保留引用。Rust 调用结束、Trap 或 Future 被丢弃时清理堆。低层 C 宿主保留调用结果时，须在复用前 reset 或在结束时销毁 Isolate。释放时间不保证等于离开作用域的时间。

原生资源的内存和句柄数量由宿主限制。脚本 fuel 无法中断 C 函数或析构函数。对具有线程亲和性的对象，宿主必须让创建、访问和释放发生在允许的线程上。清单和适配器属于可信代码，类型检查无法验证 C 库实际的所有权行为。

### 可空句柄和可恢复的 C 错误

Tyle 的导入签名决定 C 调用约定。清单仍按导入名授权，生成的 C 静态断言会检查输出参数的类型与指针层数。以下用 `Database` 表示映射到 `sqlite3` 的 opaque 类型。

| Tyle 返回类型 | C 函数原型 | 行为 |
|---|---|---|
| `Database` | `sqlite3 *f(void)` | NULL 触发 T015 |
| `Option<Database>` | `sqlite3 *f(void)` | NULL 返回 None |
| `Result<Database, i32>` | `int32_t f(sqlite3 **out)` | 成功时转交一个非空句柄 |
| `Result<Option<Database>, i32>` | `int32_t f(sqlite3 **out)` | 成功时还允许返回空句柄 |
| `Result<i64, i32>` | `int32_t f(int64_t *out)` | 成功时读取完整的 64 位结果 |
| `Result<void, i32>` | `int32_t f(void)` | 只返回状态码 |

`Option<Database>` 也能作为输入参数，None 传递 NULL，Some 在调用期间借出指针。此约定仅适用于已映射的 C 句柄。普通值没有隐式的空值表示。

`Result<T, i32>` 约定 0 表示成功，其他状态码原样返回 Err。除 void 外，最后一个 C 参数是输出指针，排在脚本显式参数之后。除表中类型外，也支持已有的标量、字符串与字节视图、按值结构体映射。成功时 C 函数必须写入有效结果，失败时由 C 负责清理部分分配的资源，运行时不会读取输出参数。其他错误类型或使用 errno 的 API 需要适配器。

[SQLite 报表示例](../examples/aot-sqlite/report.tyl) 可以直接传播建表失败。

```tyl
import fn execute(db: Database, sql: str) -> Result<void, i32>;
import fn query(db: Database, sql: str) -> Result<i64, i32>;

fn total(db: Database) -> Result<i64, i32> {
    execute(db, "CREATE TABLE items (amount INTEGER)")?;
    query(db, "SELECT count(*) FROM items")
}
```

[Rust 宿主](../examples/aot-sqlite/src/main.rs) 收到两层 Result。外层表示执行是否发生 Trap，内层表示数据库状态。示例在同一个 Isolate 上验证缺表错误、最小有符号整数和正常求和。

### 连续切片与批量调用

[Zlib 示例](../examples/aot-zlib) 将一个含零字节的 `Vec<u8>` 直接传给 `adler32_z`。在使用 LP64 的 Linux 上安装 zlib 开发包后，运行以下命令，预期输出 `137953950`。其他平台请先核对 zlib 的 uLong 与目标 usize 类型。

```sh
target/release/tyle aot examples/aot-zlib/main.tyl --ffi examples/aot-zlib/bindings.toml -o target/checksum
target/checksum
```

一个 `Vec<T>` 或 `Array<T,N>` 形参展开成两个连续的 C 参数 `const T *data, size_t len`。长度按元素计，空向量传 NULL 和 0。元素支持整数、浮点、bool、str、bytes 及已映射的 C 结构体。字符串元素的类型为 TyleStr。单个 bytes 参数仍按 TyleBytes 值传递。

C 返回切片使用 [tyle_aot.h](../crates/build/src/aot/tyle_aot.h) 中的具名视图。例如 `import fn tail(xs: Vec<i64>) -> Vec<i64>;` 可以绑定下面的 C 函数。

```c
TyleI64Slice tail_view(const int64_t *xs, size_t n) {
    return n ? (TyleI64Slice){xs + 1, n - 1} : (TyleI64Slice){NULL, 0};
}
```

- 返回结构体切片时，在 C 头文件中写 `TYLE_SLICE(PointSlice, Point);`，并在 `[records.Point]` 增加 `slice = "PointSlice"`。对于 `Result<Vec<i64>, i32>`，最后一个 C 参数是 `TyleI64Slice *out`。
- AOT 调用前将值转换到连续缓冲区，返回时复制视图，再释放缓冲区。返回视图可以指向输入，不能指向 C 函数已经失效的栈内存。C 不得修改或保留输入指针。宿主必须保证非空指针的有效范围、对齐和可读性。
- 元素转换按数量消耗 fuel，临时缓冲区计入堆上限。Trap 后由 Isolate 重置路径释放。返回非零长度的 NULL 或定长数组长度不符会触发 T015。暂不支持可写切片、嵌套集合和需要临时缓冲区的 C defer。

### C 结构体按值传递

[标准库示例](../examples/aot-div/main.tyl) 调用 C 的 `div(83, 2)`，将商和余数相加得到 `42`。Tyle 的字段顺序与 C 头文件相互独立。

```tyl
struct Division {
    remainder: i32,
    quotient: i32,
}
import fn divide(n: i32, divisor: i32) -> Division;
```

[绑定清单](../examples/aot-div/bindings.toml) 同时指定函数名、C 类型名和每个字段对应的成员名。

```toml
headers = ["stdlib.h"]

[imports]
divide = "div"

[records.Division]
name = "div_t"
fields = { quotient = "quot", remainder = "rem" }
```

```sh
target/release/tyle aot examples/aot-div/main.tyl --ffi examples/aot-div/bindings.toml -o target/div
target/div
```

- `name` 可以是 typedef 名或 `"struct Point"` 形式的标签。Tyle 的非空具名结构体可按值作为参数和返回值。所有 Tyle 字段都须显式映射到不同的 C 成员。支持整数、浮点、bool、str、bytes 和已映射的嵌套结构体。枚举、指针、位域和容器需要适配器。
- 生成器按名称读写成员，由目标 C 编译器处理对齐、填充和调用约定。C11 静态断言检查成员类型及函数原型。传给 C 时其余未映射的普通成员由 C 初始化为零值，返回时忽略这些成员。宿主应确认零值符合库的要求。
- 结构体中的字符串与字节视图遵循相同的借用规则。返回视图须一直有效到整个返回值复制完毕，非法 UTF-8 触发 T015。Rust 混合绑定也支持该映射，可同时使用 `Builder::rust_type` 指定宿主结构体。
- 本机调用须由宿主保证前置条件。示例的除数固定为 2。若把 `div` 开放给可变输入，需在适配器中处理除零及最小整数除以 -1。Tyle 的算术 Trap 不会自动保护 C 函数内部运算。

## 两种并发边界

[示例脚本](../examples/isolate.tyl)在一个 Isolate 内用两个 `task` 共享 Ref，生成包含 Vec 和 Map 的 Update。[示例宿主](../examples/isolate.c)用四个线程并行处理 128 个输入，再从一个独立线程取回消息。生产者的堆已经释放，主线程仍能收到结果。预期输出 `42`。

```sh
"$tyle" aot --route prepare:apply examples/isolate.tyl > target/update.c
zig cc -std=c11 -O2 -ffp-contract=off -pthread -Itarget examples/isolate.c -lm -o target/isolate
target/isolate
```

- 同一 Isolate 由一个线程独占。任务共享堆和 fuel，拥有各自的显式帧链。父任务启动子任务后继续，`yield` 在任意调用深度将当前任务放到 FIFO 队尾。入口先结束也要等子任务完成。Trap 中止整组。当前 C 驱动丢弃 yield 的值，只处理调度。
- 每个 `--route producer:handler` 生成一条路由，从零依次编号。两者必须公开，签名分别为 `fn() -> T` 或 `fn(i64) -> T`、`fn(T) -> i64`。T 必须同型并由注册表自动推导为 [Sendable](../LANGUAGE.md#sendable)。`#[sendable]` 可额外断言整个函数签名。未指定 main 的模块可以只生成路由供 C 包含。
- 宿主包含生成的 C 前定义 `TY_NO_MAIN` 可去掉入口。使用 `ty_isolate_new` 和 `ty_isolate_drop` 管理实例。每次调用开始时重置上次任务组和堆。宿主必须在跨线程交接时同步，不得并发或重入使用同一实例。
- `ty_send(s, route, input, &msg)` 同步执行生产者，成功返回 0 并交出一份深拷贝的消息。零参数生产者忽略 input。宿主用线程返回值、队列等移交唯一所有权。`ty_receive(s, msg, &output)` 在本地重新构造数据并执行处理函数，无论成功或失败都会消耗消息。未投递的消息用 `ty_message_drop` 释放。错误返回 2，可以读取实例上的 `error` 和源码字节 `offset`。消息只在同一个生成模块内有效，禁止手工构造、复制指针后重复释放或持久化。
- 可选的 `TY_PTHREADS` 提供 C 宿主函数 `ty_parallel_map(route, inputs, outputs, n, workers)`。每批启动 1 到 32 个 POSIX 工作线程，每个线程复用自己的发送和接收实例，按输入下标写回。输入和输出为互不重叠的 i64 数组，只有返回 0 时输出才完整。没有常驻调度线程、内置邮箱或脚本级 parallel API。

## 运行时与限制

- 支持定宽整数、浮点、类型值、调用、分支、循环、结构体、枚举、闭包、Ref、固定数组、Vec、Map、字符串和字节串。整数算术使用检查运算。数学函数使用目标 C 数学库。浮点插值与 JSON 复用十进制转换，极端舍入可能与 VM 不同。CLI 直接打印浮点返回值时使用 C 的 9 或 17 位有效数字。
- [标准库互调示例](../crates/cli/tests/fixtures/aot/library.tyl)覆盖 UTF-8 查找、拆分、替换、大小写转换、插值、大小端读写、向量编辑、Map 查询、Ref 去重和数学运算。字符串查找返回字节偏移，找不到返回 -1。空分隔符用于 split 或 replace 时触发 T012。大小写表按可达操作生成，数据来自构建 CLI 的 Rust 工具链。搜索按最坏比较次数预扣 fuel，超长模式可能比 VM 更早耗尽预算。
- 每个 Isolate 使用独立的非移动标记清扫堆，扫描活跃和暂停的显式帧、入口结果以及传递可达对象。堆按对象和载荷估算限制为 64 MiB，未计入帧、分配器开销和在途消息。每组最多 32 条任务通道（含入口），每个任务最多 128 帧。每条消息单次复制最多 65,536 个节点、1 MiB 文本及字节内容、64 层对象深度。
- 默认每次运行 1,000,000 fuel，可用 `--fuel N` 修改。每条 IR 指令执行前扣费，部分容器操作另收载荷费用。GC、消息复制和部分库操作的成本与 VM 不完全一致。C 代码没有进程隔离和生产级资源保证。对不可信脚本继续使用受限 VM。
- 未绑定的宿主导入和未支持的可达指令报告 E410。Provider 查询、动作声明、异步请求和 select 仅在 `--rust-out` 下可用。独立程序也支持对已绑定的同步 C 导入执行 `defer`，正常退出或 Trap 时按逆序清理。C 接口尚无稳定 ABI。C 资源句柄限本次调用使用。原生执行失败返回 2。C 编译器或输出错误报告 E402。
- STC 的向量保存顺序和载荷，哈希表记录 Map 的键到槽位索引。不可变更新会复制容器。STC 5.0 探测距离只有 10 位，为限制最坏碰撞，前 1,022 个键进入索引，后续键线性查找。排序使用 STC 的向量排序。

## 复测及依赖

```sh
cargo test -p tyle-cli --locked --features aot --test aot
```

Linux 测试使用系统 cc 编译 C，并与 VM 对比 31 个示例。另测跨线程传输、错误恢复、类型拒绝、GC、fuel、数值陷阱和目标位宽。

[STC 源码](../crates/build/src/aot/stc.h)取自 [v5.0](https://github.com/stclib/STC/tree/0ccf9c3d6e114d99fc698a0200b7ecec995d5ad2)，保留上游 MIT 许可。生成程序分发时保留相应许可声明。仓库内已包含所需头文件，不需要联网。更新时运行 `python3 scripts/vendor-stc.py /path/to/STC`，本地 Git 仓库需要包含脚本固定的提交。
