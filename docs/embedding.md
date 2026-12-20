# 嵌入 Tyle

[文档目录](README.md) · [项目首页](../README.md)

## 选择宿主接口

Rust 嵌入可直接使用 [tyle 强类型绑定](../BINDINGS.md)，支持 `pub fn` 入口、Rust 函数和 trait 的自动绑定、结构体与枚举派生、具名事件回调和 Future。

[C 与 C++ 嵌入](../crates/ffi/README.md)提供头文件、静态库和动态库。用 `./scripts/test-ffi.sh` 验证两个宿主。

[浏览器 Playground 和 Node.js SDK](../web/README.md) 将编译器和寄存器 VM 一起编译到 WebAssembly。运行 `./web/build.sh` 生成静态站点和本地 npm 包目录。

## GUI 与响应式状态

[Plico 桌面示例](../gui/README.md)由 Tyle 定义设置面板与点击回调。运行 `cargo run --locked --manifest-path gui/Cargo.toml`。追加 `-- --permissions` 可打开[权限计算器](../gui/README.md#unix-权限计算器)。

用 [Signal](../SIGNALS.md) 追踪状态依赖。[异步更新面板](../experiments/plico/UPDATES.md)演示脚本样式、Rust 函数和异步 HTTP 请求。[窗口测量](../experiments/plico/PANEL_WINDOW.md)记录 1000 行组件的挂载和更新开销。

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

## 可选的状态热重载

需要保留 UI 状态时，用 `#[state]` 标出一个结构体并提供 `#[pure] fn init() -> AppState`。宿主按需调用 `tyle_compiler::reload::LiveModule::reload`，无需文件监听器。运行 `cargo run -q -p tyle-compiler --example reload` 可看到[旧脚本](../examples/reload/v1.tyl)的用户名和计数保留，[新脚本](../examples/reload/v2.tyl)的新增字段采用初值。

[宿主示例](../crates/compiler/examples/reload.rs)中的 `call` 自动将状态作为第一个参数，成功返回同一状态类型才更新它。调用 `collect` 时状态始终保留，宿主需传入其他仍使用的堆值。重载先编译、验证、检查新授权，再在独立堆上初始化和复制字段。成功后独占替换，失败时旧版本仍可用。旧模块可通过 Arc 留给独立 VM 中的在途任务。重载期间两代内存同时存在，初始化受 fuel 和工作区限制，宿主复制字段会额外消耗时间与内存。详见[状态规则](../LANGUAGE.md#可选状态)。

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

需要把执行权定期交回 GUI 事件循环时，用 `task.resume(10_000)` 代替 `task.next()`。收到 `Step::TimeSliceExpired` 后保存任务，下一帧再恢复。时间片不会重置总 fuel。异步宿主可用 `task.drive().await`，或通过 `drive_with_slice` 自选每次 poll 的指令上限。见[宿主时间片](../RUNTIME.md#宿主时间片)。

运行 `cargo run -q -p tyle-cli -- run examples/async.tyl` 输出 42。CLI、`Vm::call` 和 Wasm 同步执行至返回或 Trap，跳过中间值的导出。需要暂停时使用寄存器 VM 的 `task` 接口。见[语言规则](../LANGUAGE.md#有栈协程)和[任务生命周期](../RUNTIME.md#任务生命周期)。

## 异步宿主请求

```tyle
#[suspend] import fn lookup(key: str) -> i64;
fn load() -> i64 { return lookup("answer") + 1; }
fn main() -> i64 { return load(); }
```

运行 `cargo run -q -p tyle-compiler --example suspend` 输出 42。[Rust 示例](../crates/compiler/examples/suspend.rs) 展示授权、提交请求和恢复协程。详见[宿主协议](../RUNTIME.md#可挂起的宿主调用)。

## 启动子任务

在普通函数中用 `task worker(1);` 启动返回 void 的子任务。寄存器 VM 按 FIFO 在 yield 或任务结束时切换。整个任务组共享 fuel，任意 Trap 都终止整组。运行 `cargo run -q -p tyle-cli -- run examples/tasks.tyl` 得到 42。见[示例](../examples/tasks.tyl)、[语义与执行顺序](../LANGUAGE.md#task-并发语句)和[宿主容量配置](../RUNTIME.md#并发任务组)。Wasm 暂不支持 task。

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

固定缓冲区不会自动回退到系统堆。上限或固定分区耗尽返回 `HeapLimit`，分配器拒绝申请返回 `OutOfMemory`。编译、验证、模块、宿主注册表与回调、可选 Wasmi 引擎有独立的内存需求。[运行时文档](../RUNTIME.md#内存和回收协议) 说明分区、日志和计量边界。

寄存器 VM 默认开启自动增量 GC。直接创建 VM 并调用脚本即可。需要跨调用保留的堆值用 `vm.persist(value)?` 登记，释放句柄后 GC 才能回收它。返回给 Rust 的自有 String、Vec 等无需登记。

短生命周期的一次性 VM 可以用 `vm.set_auto_gc(false)` 关闭自动回收。手动管理时，可在调用间用 `vm.runtime.collect_if_needed(&roots)` 按阈值回收，或用 `vm.runtime.collect(&roots)` 强制全量回收。详见[运行时文档](../RUNTIME.md#内存和回收协议)和[GC 测量记录](../experiments/gc/README.md)。

## 宿主授权与确定性

宿主通过 `Runtime::grant` 为 `import fn inc(x:i64)->i64;` 这样的声明提供签名、预扣成本和 Rust 函数。通过 `provide` 绑定供 `dep::get(T)` 查询的 Provider，`allow_missing` 授权查询不存在的 Provider，`allow_actions` 授权脚本通过 `build::action(name, input)` 声明动作。link 和调用入口检查整个模块，执行操作时再次检查。错误终止会回滚本次动作声明。宿主回调自身的外部副作用不能回滚。enable_recording 记录成功的宿主调用和 Provider 查询，记录使用外部类型标识、内容及宿主键。确定性执行要求宿主提供稳定的输入和对象键。
