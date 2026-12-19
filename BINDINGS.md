# Rust 与 Tyle 互调用

依赖工作区的 `tyle` crate 可使用绑定宏和类型化调用。只需寄存器 VM 的宿主仍可单独依赖 `tyle-vm`。运行 `cargo run -q -p tyle --example bindings`，由 [Rust 宿主](crates/tyle/)examples/bindings.rs) 拼接声明和 [Tyle 函数](examples/bindings.tyl)，得到 42。该脚本片段依赖宿主提供的声明，不能单独交给 CLI 编译。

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
- Rust 的 `#[tyle::export]` 生成同名模块，提供 `declaration()` 与 `grant(&module, &mut vm.runtime, cost)`。声明由宿主在编译前拼入源文件，成本在导入执行前扣除。用 `vm.runtime.link(&module)` 在启动前检查所有导入。注册过宏绑定的 Runtime 只接受当前注册表，替换模块后重新创建 Runtime 并显式授权。
- `#[tyle::export] trait Widget` 生成 `WidgetBinding`，其声明包括 `interface Widget`、`opaque RustWidget`、`WidgetAdapter` 和方法导入。用 `WidgetBinding::grant` 一次授权整个 trait，返回 `HostPtr<Box<dyn Widget + Send + Sync>>`。只开放部分能力时应拆分 trait。支持同步的具体 `&self` 方法。虚调用由 Rust 完成。参见[可运行测试](crates/tyle/)tests/bindings.rs)。
- 绑定宏依赖 Rust crate 名 `tyle`。生成的声明参与正常的名称检查和语法检查，源位置按拼接后的文本计算。程序员仍需选择权限、执行预算和宿主对象的生命周期。

## 类型映射

| Rust | Tyle | 说明 |
| --- | --- | --- |
| bool、i8 至 i64、u8 至 u64、f32、f64 | 同名类型 | 无隐式转换 |
| () | void | 用于无返回值操作 |
| String、&str | str | 同步回调可借用输入，写入脚本时复制 |
| &[u8] | bytes | 任意二进制，和 Vec<u8> 区分 |
| Vec<T> | Array<T> | 按元素转换 |
| Option<T>、Result<T,E> | 同名泛型 | 支持嵌套，Result 的 Err 与运行时 Trap 分离 |
| Arc<T> | ptr<T> | T 实现 Tyle、Send、Sync 且为静态类型。共享原分配，GC 或撤销释放堆持有的强引用 |
| 具名字段 struct、enum | 同名声明 | 用 `#[derive(tyle::Tyle)]`，引入 `use tyle::Tyle;` 后用 `T::declaration()` 生成声明 |
| Callback<A,R> | str | 以公开函数名注册事件，转换时检查签名 |

派生宏支持非泛型结构体和三种枚举变体。每个自定义类型的声明只拼接一次。字段、变体按声明顺序核对名称、类型和形状。拒绝递归派生结构，派生类型检查深度上限 32，一次检查最多进入 4096 个派生类型。

## 事件与异步

`#[tyle::export] fn on_click(save: tyle::Callback<(i64,), i64>) -> bool` 可接收脚本的 `on_click("save")`。脚本须声明 `pub fn save(x:i64)->i64`。宿主保存句柄，等 VM 归还后用 `save.call(&mut vm, (value,), fuel)` 触发。句柄持有模块，不持有 VM、寄存器或 GC 数据。可以在同一模块的另一实例中调用。模块重新编译后旧句柄返回 InvalidHandle。名称在注册时解析。宿主若只允许特定事件处理器，还应限制可选函数。

Rust 的 `#[tyle::export] async fn fetch(key:String)->String` 自动生成 `#[suspend] import fn`。脚本用普通调用语法，Rust 宿主用 `entry.call_async(&mut vm, args, fuel).await`。Future 和完成结果须满足 Send 与静态生命周期。入参应使用自有数据。宿主负责执行器，VM 负责把结果写回对应挂起点。驱动器消费脚本 yield，每次轮询最多处理 64 次调度步骤。丢弃未完成的调用会释放各挂起 Future 并回滚待提交动作。外部副作用无法回滚。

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

宿主把 `button::declaration()` 加入源码并调用 `button::grant`。setup 完成后可取出 handler，释放锁，再执行 `handler.call(&mut vm, (1,), 500)`。支持通过 call_async 驱动可挂起闭包。可以用 `let handler = vm.persist(handler)?;` 自动登记并在注销时 drop。若手动管理，每次 GC 都要把 `handler.root()` 加入根集合，例如 `vm.runtime.collect(&[handler.root()])`。仅克隆 Rust 句柄不会自动登记 GC 根。注销事件时释放句柄并停止保留根。跨堆、跨模块或环境被回收后调用会返回 InvalidHandle。回调中不要重入正在执行的 VM。参见[完整测试](crates/tyle/)tests/bindings.rs)。

## 宿主调用点

寄存器 VM 通过 `Runtime::grant_with_site` 注册带上下文的同步导入，回调额外接收 `tyle::vm::CallPath`。`sites()` 按根到宿主调用点的顺序迭代 `(function, instruction)`，在同一个已验证模块的多次执行中稳定。两个调用相同辅助函数的位置有不同的调用路径。路径只借用当前活动栈，宿主需要保存时自行复制或哈希。直接运行 Runtime、延迟清理以及当前 WASM 后端没有这个寄存器 VM 调用路径。

## 批量宿主命令

`Runtime::grant_batched` 为不需要即时返回值的命令提供有界队列。脚本仍调用普通的 `import fn ... -> void`，宿主注册时为命令指定标签。`begin_batch`、`finish_batch` 和相应的 `Task` API 允许一次消费整批命令。每条命令带有 `CallPath::fingerprint()` 的调用点身份和借用参数，参数在处理前由 VM 保持存活。同步宿主可直接在 `Module::with_schema_cache` 中处理批量转换，避免重复验证同一已验证模块的 Rust 类型结构。实际的 Diff 或外部副作用应在宿主成功消费批次后提交。

## 资源边界

宏展开、注册、Rust Future、转换缓冲区、Arc 对象和用户回调可以使用宿主分配器。VM 固定工作区不限制这些分配。为限制共享载荷重复展开，每次读出一个 Rust Vec 时对其嵌套 Vec 和 String 合计限制 16 MiB，独立 String 也受此限制。超过时返回 HeapLimit。该限制不覆盖整次请求、宿主对象或自定义转换。对大型输入应限制导入成本、数据规模与宿主运行时间。需要控制复制或使用预分配池时可直接使用 [VM 接口](RUNTIME.md)。

## Rust 错误

`Diagnostic`、`VerifyError`、`Trap`、`Failure` 和 `ReloadError` 使用 SNAFU 实现 `Display` 和 `std::error::Error`。宿主可用 `?` 传播错误，按 `Diagnostic.code` 或 `Failure.trap` 分类。字节区间左闭右开。VM 返回固定大小的 `Failure`，宿主在执行结束后按需格式化。

热重载错误的元组变体改为具名字段。匹配 `ReloadError::Execution { source }` 可取得 `Failure`，再通过 `source.trap` 判断原因。`Compile` 和 `Trap` 也用 `source` 字段，`Incompatible` 使用 `name` 字段。
