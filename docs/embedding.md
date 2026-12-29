# 嵌入 Tyle

[文档目录](README.md) · [项目首页](README.zh-CN.md)

## 选择宿主接口

Rust 嵌入可直接使用 [tyle 强类型绑定](BINDINGS.md)，支持 `pub fn` 入口、Rust 函数和 trait 的自动绑定、结构体与枚举派生、具名事件回调和 Future。

可信脚本可以用 [tyle-build](aot.md#用-cargo-构建) 在 Cargo 构建脚本中直接生成 Rust 函数、宿主 trait 和静态库。支持本地 Future、select、defer 和 Isolate 复用。

[C 与 C++ 嵌入](../crates/ffi/README.md)提供头文件、静态库和动态库。用 `./scripts/test-ffi.sh` 验证 C、C++、聚合值回调和[异步事件循环](../crates/ffi/README.md#由宿主驱动异步任务)。

[浏览器 Playground 和 Node.js SDK](../web/README.md) 将编译器和寄存器 VM 一起编译到 WebAssembly。运行 `./web/build.sh` 生成静态站点和本地 npm 包目录。

## GUI 与响应式状态

[Plico 桌面示例](../gui/README.md)由 Tyle 定义设置面板与点击回调。运行 `cargo run --locked --manifest-path gui/Cargo.toml`。追加 `-- --permissions` 可打开[权限计算器](../gui/README.md#unix-权限计算器)。

用 [Signal](SIGNALS.md) 追踪状态依赖。[异步更新面板](experiments/plico/UPDATES.md)演示脚本样式、Rust 函数和异步 HTTP 请求。[窗口测量](experiments/plico/PANEL_WINDOW.md)记录 1000 行组件的挂载和更新开销。

## 增量编译

为 `tyle` 或 `tyle-compiler` 开启 `incremental` feature，并为每个持续编辑的项目保留一个 `Project`。LSP 已使用此模式。`Project::default()` 保持全量编译。缓存随会话释放，不跨进程共享。

```rust
// loader 实现 tyle_compiler::Loader，加载当前工作区的文本。
let mut project = tyle_compiler::Project::incremental();
let first = project.compile("app", &mut loader, true)?;
// 编辑后用同一个 project 再次加载。
let next = project.compile("app", &mut loader, true)?;
let stats = project.incremental_stats();
```

文件负责组织源码，包负责共享命名空间和缓存检查结果，模块负责分发。宿主的 `Loader::resolve` 返回规范包标识，引用同一包的不同别名共享一份缓存。

- 语法按文件缓存。单包项目直接重查整个包。多包项目中，修改文件会重查它所在的整个包，包括其他文件里的私有调用方。统计中的 `checked` 和 `reused` 按函数体计数。
- 只修改普通函数体或私有参数名时，其他包可以复用 IR。改变导出函数签名时，直接导入该包的所有包一起重查。入口隐式依赖宿主提供的 prelude。编译器每轮重新执行全局效果检查、纯函数折叠和完整 IR 验证。
- 缓存依赖当前项目的类型布局和函数编号。包集合、函数名和顺序、类型布局、全局声明或目标位宽变化可能导致全量检查。只复用完整的包，涉及闭包生成、常量引用或跨声明源码位置的包可能需要重查。泛型特化的后续轮次完整检查。
- 当前在同一进程中顺序检查各包，最终生成一份已验证模块。缓存还不能作为独立的包产物跨进程链接。

- 单文件 `compile_file`、`LiveModule::reload`、`extension::Compiler::compile_in` 和 `Host::compile_with_in` 只复用分词前缀，重新检查整份源码。宿主绑定每次重新授权，扩展每次重新提取产物。
- 仅需已验证 IR 时，包项目用 `compile_ir`，单文件用 `compile_file_ir`。AOT 可以直接交给 `tyle_build::Native::compile`，同一进程内也可用 `Builder::compile_in` 复用项目。

## 使用独立寄存器 IR

`tyle-ir` 定义类型注册表、寄存器指令、源码区间、内建操作签名、错误和验证器。它不依赖编译器、VM 或 Cranelift。函数的前 `params` 个寄存器存放实参，寄存器允许重复写入，跳转目标是函数内的指令索引。验证通过的模块只读。

从源码生成 IR 时可调用 `tyle_compiler::compile_ir`。注册过属性扩展的宿主可用 `extension::Compiler::compile_ir` 同时取得 IR 和扩展产物。两个入口都跳过最终的 VM 字节码生成。编译器仍依赖 VM 来执行常量、类型表达式和纯函数折叠。

```rust
use tyle_ir::Value;
use tyle_jit::{Cranelift, Engine};

let ir = tyle_compiler::compile_ir(b"pub fn inc(x:i64)->i64{x+1}").unwrap();
let native = Cranelift.compile(&ir, "inc").unwrap().unwrap();
assert_eq!(native.call(&[Value::I64(41)], 100), Ok(Value::I64(42)));
let module = tyle_vm::VerifiedModule::from_ir(ir);
assert!(module.frame_size(0).is_some());
```

该例需要启用 `tyle-jit` 的 `cranelift` 功能。自定义后端可以只依赖 `tyle-ir`，借用 `&tyle_ir::VerifiedModule`，通过 `functions()`、`signature(id)` 和 `registry()` 读取指令与类型。手写指令用 `tyle_ir::verify` 或 `verify_with` 验证。修改指令前调用 `into_ir()` 消耗验证结果，修改后重新验证。见[同一份手写 IR 在两个后端上的测试](../crates/jit/tests/equivalence.rs)。

`tyle_vm::VerifiedModule::from_ir` 消费已验证的 IR 并分配槽位、生成分发字节码。`into_verified_ir()` 可丢弃 VM 元数据并取回已验证的 IR。原有的 `tyle_compiler::compile` 和 `tyle_vm::verify` 仍直接返回 VM 模块。`tyle::ir` 与 `tyle_vm::ir` 都重导出共享接口。自定义 JIT 的 `Engine::compile` 和扩展的 `FunctionView::module` 现在接收共享 IR，旧代码中显式使用的 VM 模块类型需要相应调整。

## 直接调用寄存器 VM

依赖 `tyle-compiler` 和 `tyle-vm`。`compile` 接受库，`compile_script` 检查入口，`compile_named` 接受宿主的模块名和版本。预构造指令的宿主只需依赖 VM，见[最小宿主](../crates/vm/examples/minimal.rs)。

```rust
use tyle_vm::{Frame, Slot, Type, Value, Vm};
let m = tyle_compiler::compile(
    b"fn select(flag:bool,a:type,b:type)->type{if flag{return a;}return b;}"
).unwrap();
let mut slots = [Slot::default(); 3];
let mut frames = [Frame::default(); 1];
let mut vm = Vm::new(&m, &mut slots, &mut frames);
let args = [Value::Bool(false), Value::Type(Type::Bool), Value::Type(Type::I64)];
assert_eq!(vm.call("select", &args, 10), Ok(Value::Type(Type::I64)));
```

可跨线程共享 VerifiedModule。函数前 params 个寄存器对应形参。frame_size 返回物理槽数，slots_for_depth 用最大帧宽乘深度，溢出返回 None。CLI 可失败预分配 128 帧。调用返回或失败后清空用过的工作区。M1 基础指令的执行路径保持零分配。使用扩展对象、原生操作或 Wasmi 时会用到额外的内存。

### 从宿主读写脚本引用

脚本可声明 `import fn revise(out: &mut i64) -> bool;`，用 `revise(&mut n)` 传入可变绑定。Rust VM 回调通过 `Heap::read_ref` 和 `Heap::write_ref` 操作该引用。使用当前模块的 Registry。读写都需要传入 `&mut fuel`，用于支付路径遍历和容器复制的成本。只读参数写作 `&T`，调用 `write_ref` 会返回 `SignatureMismatch`。写入检查载荷类型，并沿用 GC 和事务回滚机制。跨回调保存句柄时仍需显式持久化。

宿主属性扩展能在已有语法上添加约定。[扩展示例](../crates/compiler/tests/compiler_extensions.rs)注册 `#[inspect_output]`，从已检查的 `Expression::Address` 读取实参类型，宿主随后按该签名授权导入。扩展还能从 `FunctionView::mutable_params` 查看哪些参数的局部副本可变。声明属性本身不会授予调用权限。

`&mut T` 是有类型的 GC 句柄，不能直接转为 C 地址。宿主拥有的外部资源继续使用 `opaque`。

## 可选的状态热重载

需要保留 UI 状态时，用 `#[state]` 标出一个结构体并提供 `#[pure] fn init() -> AppState`。宿主按需调用 `tyle_compiler::reload::LiveModule::reload`，无需文件监听器。运行 `cargo run -q -p tyle-compiler --example reload` 可看到[旧脚本](../examples/reload/v1.tyl)的用户名和计数保留，[新脚本](../examples/reload/v2.tyl)的新增字段采用初值。

[宿主示例](../crates/compiler/examples/reload.rs)中的 `call` 自动将状态作为第一个参数，成功返回同一状态类型才更新它。调用 `collect` 时状态始终保留，宿主需传入其他仍使用的堆值。重载先编译、验证、检查新授权，再在独立堆上初始化和复制字段。成功后独占替换，失败时旧版本仍可用。旧模块可通过 Arc 留给独立 VM 中的在途任务。重载期间两代内存同时存在，初始化受 fuel 和工作区限制，宿主复制字段会额外消耗时间与内存。详见[状态规则](LANGUAGE.md#可选状态)。

## 协作式任务

[有栈协程示例](../examples/async.tyl) 展示普通函数嵌套调用和带值或无值的 `yield`。以下示例从仓库根目录读取脚本并逐次恢复。应用也可以将任务保存在事件循环中，每帧调用一次 `next()`。

```rust
use tyle_vm::{Frame, Slot, Step, Value, Vm};
let source = std::fs::read("examples/async.tyl").unwrap();
let module = tyle_compiler::compile(&source).unwrap();
let mut slots = vec![Slot::default(); module.slots_for_depth(2).unwrap()];
let mut frames = [Frame::default(); 2];
let mut vm = Vm::new(&module, &mut slots, &mut frames);
let mut task = vm.task("main", &[], 100);
assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(10))))));
assert_eq!(task.next(), Some(Ok(Step::Yielded(None))));
assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(21))))));
assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
assert_eq!(task.next(), None);
```

需要把执行权定期交回 GUI 事件循环时，用 `task.resume(10_000)` 代替 `task.next()`。收到 `Step::TimeSliceExpired` 后保存任务，下一帧再恢复。时间片不会重置总 fuel。异步宿主可用 `task.drive().await`，或通过 `drive_with_slice` 自选每次 poll 的指令上限。见[宿主时间片](RUNTIME.md#宿主时间片)。

运行 `cargo run -q -p tyle-cli -- run examples/async.tyl` 输出 42。CLI、`Vm::call` 和 Wasm 同步执行至返回或 Trap，跳过中间值的导出。需要暂停时使用寄存器 VM 的 `spawn` 接口。见[语言规则](LANGUAGE.md#有栈协程)和[任务生命周期](RUNTIME.md#任务生命周期)。

### 向协程回复

```rust
use tyle_vm::{Frame, Slot, Step, Type, Value, Vm};
let module = tyle_compiler::compile(b"fn main()->i64{let n:i64=yield 21;n*2}").unwrap();
let mut slots = vec![Slot::default(); module.slots_for_depth(2).unwrap()];
let mut frames = [Frame::default(); 2];
let mut vm = Vm::new(&module, &mut slots, &mut frames);
let mut task = vm.task("main", &[], 100);
assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(21))))));
assert_eq!(task.input_type(), Some(Type::I64));
task.send(Value::I64(21)).unwrap();
assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
```

收到 `Step::Yielded` 后查询 `input_type()`。返回 `None` 时可直接继续。需要回复时，用 `send` 写入，再调用 `next` 或 `resume`。可通过 `task.text`、`task.bytes` 和 `task.import_inline` 构造当前堆的值。类型不匹配或句柄失效时仍可重试。需要跨恢复保留的引用值请用 `task.persist` 注册。

## 异步宿主请求

```tyle
#[suspend] import fn lookup(key: str) -> i64;
fn load() -> i64 { return lookup("answer") + 1; }
fn main() -> i64 { return load(); }
```

运行 `cargo run -q -p tyle-compiler --example suspend` 输出 42。[Rust 示例](../crates/compiler/examples/suspend.rs) 展示授权、提交请求和恢复协程。详见[宿主协议](RUNTIME.md#可挂起的宿主调用)。

## Isolate 与消息传递

运行 `cargo run -q -p tyle --example isolate`，输出 `42`。[完整示例](../crates/tyle/examples/isolate.rs) 在工作线程生成包含字符串和向量的更新消息。工作线程退出后，主线程仍可使用消息。

```rust
let route = script.module().route("prepare", "apply")?;
let mut ui = script.workspace()?;
let mut receiver = ui.isolate()?;
let worker = std::thread::spawn(move || {
    let mut workspace = script.workspace()?;
    workspace.isolate()?.send(&route, (20i64,))
});
let update = worker.join().expect("worker panicked")?;
let total = receiver.receive::<i64>(update)?;
```

- 编译一次，在每个线程分别创建 Workspace 和 Isolate。各实例共享只读模块，各自拥有栈、堆、GC 和宿主状态。一个 Workspace 同时借给一个 Isolate，调用需要独占可变借用。实例内的 `spawn` 仍共享堆。
- `workspace.isolate()` 不安装导入，模块需要未授权导入时链接失败。选择 `workspace.session()` 会安装该 Script 配置的全部绑定。Session 是 Isolate 的兼容名称。Rust 回调自行捕获的共享状态仍由宿主管理。
- `Module::route` 在运行前检查两个公开函数。生产者的返回类型必须与处理函数的唯一参数完全相同，并满足 [Sendable](LANGUAGE.md#sendable)。每个消息固定目标处理函数，仅供同一次编译产生的模块实例使用。重新编译或热重载后要重新绑定，旧消息会被拒绝。
- `send` 同步运行生产者并返回拥有数据的 Message。宿主决定使用线程返回值、通道或自己的事件循环。`receive::<R>` 消耗该消息并同步调用处理函数，执行前核对 Rust 返回类型。两端各用一次 Host 配置的 fuel。P0 没有内置邮箱、后台线程、异步挂起或跨进程序列化。
- 用 `isolate.set_message_limits(tyle::MessageLimits { nodes: 4096, bytes: 65536 })` 分别限制每端。默认每条消息 65,536 个节点、1 MiB 字符串和字节内容，遍历深度上限为 64 层。容器、标量、标签和内联填充槽都计入节点。重复引用按展开次数计费。接收端另受本地堆和 atom 配额限制。
- 消息复制使用宿主分配的临时存储，按节点及内容限额约束，不计入指令 fuel 和 VM 堆预算。达到消息限额返回 HeapLimit。宿主需另行限制在途消息总量。发送失败不撤销已执行的生产者副作用。`Isolate::receive` 在堆空间不足且接收前已有对象时，会在调用间全量回收并重试一次快照恢复。重试不执行生产者或处理函数。最终恢复失败会回收未完成的普通对象，已驻留的 atom 会保留。低层 `MessagePayload::restore` 不主动触发回收，宿主可在调用间使用 `restore_between_calls` 并传入所有临时根。

## 启动子任务

在普通函数中用 `spawn worker(1);` 启动返回 void 的子任务。寄存器 VM 按 FIFO 在 yield 或任务结束时切换。整个任务组共享 fuel，任意 Trap 都终止整组。运行 `cargo run -q -p tyle-cli -- run examples/tasks.tyl` 得到 42。见[示例](../examples/tasks.tyl)、[语义与执行顺序](LANGUAGE.md#spawn-并发语句)和[宿主容量配置](RUNTIME.md#并发任务组)。Wasm 暂不支持 spawn。

## 每实例分配器

使用 `Runtime::new_in(limits, &allocator)` 借用实现 `std::alloc::Allocator + Sync` 的宿主分配器。也可用 [固定缓冲区示例](../crates/compiler/examples/fixed_memory.rs)，在调用前一次性分好对象表、GC 工作区和各载荷池。

```rust
use tyle_vm::{FixedBuffer, Limits, Runtime, Vm};
let buffer = &FixedBuffer::<65536>::new();
let limits = Limits { objects: 128, atoms: 8, ..Limits::default() };
let runtime = Runtime::from_buffer(limits, &buffer).unwrap();
let mut vm = Vm::with_runtime(&m, &mut slots, &mut frames, runtime);
```

```sh
cargo run --locked -q -p tyle-compiler --example fixed_memory
cargo test --locked -p tyle-compiler --test host_allocator --test allocator_edges
```

固定缓冲区不会自动回退到系统堆。上限或固定分区耗尽返回 `HeapLimit`，分配器拒绝申请返回 `OutOfMemory`。编译、验证、模块、宿主注册表与回调、可选 Wasmi 引擎有独立的内存需求。[运行时文档](RUNTIME.md#内存和回收协议) 说明分区、日志和计量边界。

寄存器 VM 默认开启自动增量 GC。直接创建 VM 并调用脚本即可。需要跨调用保留的堆值用 `vm.persist(value)?` 登记，释放句柄后 GC 才能回收它。返回给 Rust 的自有 String、Vec 等无需登记。

短生命周期的一次性 VM 可以用 `vm.set_auto_gc(false)` 关闭自动回收。手动管理时，可在调用间用 `vm.runtime.collect_if_needed(&roots)` 按阈值回收，或用 `vm.runtime.collect(&roots)` 强制全量回收。详见[运行时文档](RUNTIME.md#内存和回收协议)和[GC 测量记录](../experiments/gc/README.md)。

## 宿主授权与确定性

宿主通过 `Runtime::grant` 为 `import fn inc(x:i64)->i64;` 这样的声明提供签名、预扣成本和 Rust 函数。通过 `provide` 绑定供 `dep::get(T)` 查询的 Provider，`allow_missing` 授权查询不存在的 Provider，`allow_actions` 授权脚本通过 `build::action(name, input)` 声明动作。link 和调用入口检查整个模块，执行操作时再次检查。错误终止会回滚本次动作声明。宿主回调自身的外部副作用不能回滚。enable_recording 记录成功的宿主调用和 Provider 查询，记录使用外部类型标识、内容及宿主键。确定性执行要求宿主提供稳定的输入和对象键。

## 可选字节码加载

构建工具开启 `tyle` 的默认特性和 `bytecode`，用 `Module::compile(source)?.to_bytecode()?` 生成制品。运行端可设置 `default-features = false, features = ["bytecode"]`，调用 `tyle::Module::from_bytecode(bytes)?` 后用 `Vm::new` 执行。关闭默认特性会移除源码编译和高层 `Host` 接口。启用 `signals` 或 `jit` 会重新引入编译器。

只加载同一构建生成的可信制品。格式未稳定，头部版本不保证跨构建兼容。加载器限制输入为 16 MiB，重新分配类型身份、验证逻辑指令并生成 VM 布局。解码先于验证，临时分配不受 VM 堆预算约束。宿主仍需单独授权导入，运行时对象和权限不会随制品保存。

## 选择 VM 体积和执行能力

直接嵌入 `tyle-vm` 时，可以关闭默认特性，按需启用下表中的能力。Cargo 会合并依赖图中的特性，`tyle-compiler` 和高层 `tyle` 默认依赖完整 VM。需要裁剪时可把源码编译放在单独的构建工具中，并用 `cargo tree -e features -i tyle-vm` 检查最终依赖。

| 特性 | 启用的脚本能力 |
|---|---|
| `collections` | Vec 和 Map 的构建、访问与更新，Ref 的集合操作 |
| `stdlib` | Library 指令，包括数学、位运算、格式化、字符串和集合方法，自动启用 collections |
| `json` | JSON 编解码，自动启用 collections |
| `reflection` | 运行时查询名称、字段、变体和方法，自动启用 collections |
| `tasks` | spawn、yield、挂起导入和 select |
| `loop-specialization` | 对可识别的循环和递推序列使用快速路径，关闭后仍可运行普通循环 |

以上特性默认全部启用。`compact-bytecode` 和 `bytecode` 仍需单独开启。IR 验证始终完整执行。链接前可用 `module.missing_feature()` 获取第一处所缺特性和源码区间。模块即使只在不可达函数中使用了被裁剪的操作，链接和执行也会返回 `PermissionDenied`。特性控制脚本操作，低层 Rust 宿主仍可操作堆数据。

```sh
cargo build --locked -p tyle-vm --release --no-default-features --features loop-specialization --example minimal
cargo build --locked -p tyle-vm --profile small --no-default-features --example minimal
python3 scripts/vm-metrics.py
```

Linux CI 用 strip 后的最小 VM 宿主减去空宿主，计算文件大小增量。默认 release 配置的增量预算是 640 KiB，其他配置的独立预算见 [vm-metrics.py](../scripts/vm-metrics.py)。

仓库的 `small` 配置启用体积优化、完整 LTO、单代码生成单元和 panic abort。外部宿主需要在自己的 workspace 根配置 profile。依赖 panic 展开的宿主应保留原有 panic 策略。

## 帧间回收和输出

在两次调用之间，可以使用 `isolate.gc_step(64)`，低层接口是 `runtime.gc_step(&roots, 64)`。低层宿主必须传入所有仍需使用的临时根，持久根、Provider 和批处理队列由 VM 保护。

- `Swept { reclaimed }` 返回这次释放的对象数。扫描上限是传入值、堆的窗口配置和自适应窗口三者的最小值。
- `FullRequired` 表示当前增量策略要求完整回收。宿主可以选择合适的时机调用 `isolate.collect()` 或 `runtime.collect(&roots)`。
- `Idle` 表示零预算或空堆，`Disabled` 表示增量回收已关闭。

主动小步回收不会升级为全量回收。窗口上限不限制根枚举、析构或经过的时间。脚本执行中的自动 GC 仍然可能触发全量回收，并单独计入 fuel。

宿主调用的链接检查在同一个 VM 内复用。改动授权、替换 Runtime 或启用输入记录会使缓存失效。回调结果、实参和返回值检查仍按次执行。

`Host::output_with_flush` 和 `Runtime::grant_output_with_flush` 支持 `OutputFlush::Always`（默认）、`OnNewline` 和 `Manual`。按换行刷新也识别传入文本中的换行。手工模式需由宿主保留 writer 并自行处理 flush 错误。写入仍然同步，慢设备可能阻塞调用线程。
