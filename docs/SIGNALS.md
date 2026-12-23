# Signal 嵌入实验

在 Rust 宿主的 `tyle` 依赖上启用 `features = ["signals"]`。默认构建不引入依赖图，这个可选模块使用现有 Tyle 语法、闭包和宿主导入，未添加关键字。

```sh
cargo run --locked -p tyle --features signals --example signals
cargo test --locked -p tyle --features signals --test signals
```

[完整宿主示例](../crates/tyle/examples/signals.rs)先输出 `Double: 0`，跨一次垃圾回收后输出 `Double: 4`。两次加一只触发一次通知。

```rust
import fn display(label:str)->bool;

fn mount()->Signal<i64> {
    let count=signal(0);
    let doubled=computed([count] || count.get()*2);
    let _=effect([doubled] || {
        let _=display("Double: ${doubled.get()}");
    });
    count
}

fn increment(count:Signal<i64>) {
    batch([count] || {
        count.update([] |n| n+1);
        count.update([] |n| n+1);
    });
}
```

## 持久化面板与多次调用

嵌入带有编译器扩展的 UI 时，用 `Host::compile_reactive_with(&compiler, source, max_nodes)` 得到 `ReactiveWorkspace` 和扩展产物。工作区持有模块、堆、响应式图和固定栈，默认开启自动增量 GC。需要对照全量模式时，可通过 `compile_reactive_with_heap` 传入 `ReactiveHeap { incremental: false, ..Default::default() }`。用 `workspace.transaction(|session| ...)` 在同一事务中执行多个同步调用。用 `session.persist(closure)` 持有跨调用的脚本闭包，再用 `session.invoke(&handle, args, fuel)` 调用。返回 Err 会撤销本次事务中的 Ref 写入和响应式节点注册，宿主 I/O 与堆分配不会回滚。每次调用单独计量 fuel。

[工作区测试](../crates/tyle/tests/signals.rs)覆盖跨调用回滚与持续调用。[Plico 设置面板](experiments/plico/SETTINGS.md)展示实例挂载、订阅和卸载。普通 `Workspace::session()` 仍然按次创建独立运行时。

## 实现

[依赖图、动态订阅、失效传播和调度](../crates/tyle/src/signals/graph.tyl)以及[值操作](../crates/tyle/src/signals/graph_typed.tyl)都由 Tyle 实现。节点是 `&mut RxRecord`，只有一条输入边时，下一次求值的首次读取若命中原输入即可保留该边。首次读取改变或整次没有读取都会移除旧边。多输入仍按读取重建。第二个订阅者加入后，订阅列表改用可变数组 Ref。待通知队列按整数编号去重，批末排序执行。有序编号可快速追加，较大的乱序队列在扩容时可建立索引。跨层传播会复用第一组子节点，存在多组时才构建可变队列。快照、稳定删除和排序仍有开销。

通用 [&mut T](../examples/refs.tyl) 在普通脚本里也可用，无需开启 signals。复制或捕获 Ref 会共享同一份状态。`get()` 和 `set(x)` 本身不触发依赖追踪或通知。VM 负责类型验证、GC 和可选的写入回滚。[宿主注册表](../crates/tyle/src/signals/pool.rs)维护句柄、根、节点额度和生命周期。见[基准记录](../experiments/signals/README.md)。

## 类型和时序

| T | 创建 Signal<T> | 创建只读 Computed<T> |
| --- | --- | --- |
| i64 | signal | computed |
| bool | signal_bool | computed_bool |
| f64 | signal_f64 | computed_f64 |
| str | signal_str | computed_str |

- `get()` 在当前计算或订阅中记录直接依赖。每次重新求值都按实际读取重建依赖，包括条件分支。计算结果按需缓存，源变化后沿依赖图传播失效。若计算结果最终相同，已排队的订阅仍会运行。
- `set(x)` 按 VM 的同型值相等规则跳过相同值。字符串按内容比较。`update(f)` 先读取当前值，再写入回调结果。
- `effect(f)` 返回 `RxEffect`。批次外直接同步执行一次，之后在依赖变化时重新执行。订阅独立于返回句柄的存活期，移除组件时调用 `dispose(handle)`，再次释放返回 false。丢弃句柄意味着订阅可能保留到 VM 销毁。
- `batch(f)` 允许嵌套。写入立即生效，读取能看到最新值，订阅在最外层结束后按注册顺序去重执行。批内新注册的订阅也会延后。
- 计算和订阅执行期间只允许读取响应式状态，禁止写入、注册、释放及开启批次。循环读取触发 HostError。计算中的普通导入仍可有副作用，应避免依赖未被追踪的外部可变状态。

## 宿主和资源边界

用 `tyle::signals::compile` 编译单文件源码。它在用户源码后追加库声明，保留用户字节偏移。库占用同一套源码、类型和函数上限。为库保留 `Rx*`、`rx*`、`pool*`、`flush_effects` 以及表中的公开名称。内部声明在同一个模块中可见，不能将它们当作权限边界。

1. 先创建 Vm，注册脚本需要的其他导入，再调用 `ReactiveVm::new(vm, max_nodes)` 完成链接。所有调用使用 `ReactiveVm::call`，宿主应自行限制可调用的入口。单个任务拥有追踪栈，禁止派生任务。回调和计算共享当前调用的 fuel、槽和帧限制。
2. 宿主跨调用保留返回值时使用 `persist`。用 `text` 写入字符串，通过 `heap()` 读取。可在创建包装器前开启自动、增量 GC，也可调用 `collect` 并传入其他活跃根。缓存的字符串和订阅闭包拥有强根。在下一次注册节点时由 `rxSweep` 清理已失去脚本句柄的源和计算，期间其缓存可能继续占用内存。
3. 节点上限为 1 至 65536，依赖边总数上限是节点额度的 8 倍。超限触发 HeapLimit。节点内容和依赖数组受 VM 堆限制，按脚本指令、容器操作及 GC 工作计费。宿主注册表和回滚日志另占宿主内存。
4. `ReactiveVm::call` 记录每个 Ref 首次修改前的值，Trap 时恢复本次调用的所有 Ref 和注册表变更，包括用户自己的 Ref。外部宿主副作用和堆分配不会回滚。`batch` 只控制通知时机。普通 Vm 默认不记录回滚日志。
5. 弱句柄扫描和失败恢复未按实际工作量逐项计费。内部导入可被同模块脚本直接调用并破坏本模块的响应式状态。此实验尚未针对恶意脚本独立审计。

[1000 行窗口实验](../experiments/plico/README.md)使用宿主提供的文本更新操作。Signal 运行时本身不持有窗口或 UI 节点。
