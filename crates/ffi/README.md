# Tyle C 与 C++ 嵌入

[公共头文件](include/tyle.h) 与库按同一版本构建。当前 ABI 为实验版本。Linux 上用以下命令构建并验证动态链接，脚本需要 Python 3、C11 与 C++17 编译器。

```sh
cargo build --locked --release -p tyle-ffi
./scripts/test-ffi.sh
```

[C++ 示例](tests/host.cpp) 用 unique_ptr 持有模块，为脚本显式授权同步函数 offset，依次验证缺少权限、fuel 不足和成功返回 9007199254740995。[C 测试](tests/host.c) 覆盖 UTF-8、内嵌零、二进制、类型值、浮点位模式、私有函数、错误签名及异常输入。[聚合值测试](tests/records.c) 覆盖嵌套回调、跨模块标签、定长数组、重复键和循环输入。包括下方异步示例，共五个宿主程序单独编译执行，cargo test 不运行它们。

## 生命周期和权限

1. 用 `tyle_compile` 编译单文件源码。成功后句柄持有已验证模块、预分配的帧和槽。depth 必须大于零，heap_bytes 设置脚本堆字节预算。堆字节预算、帧区和槽区分别最多 64 MiB。对象和 atom 另受 VM 默认上限约束。宿主、编译和输出缓冲区不计入脚本堆。
2. 每个同步导入用 `tyle_grant` 提供名称、参数和结果的标签、额外 fuel 成本、回调及用户编号。最多 128 个回调参数。同名授权替换旧绑定。VM 在调用前核对整个模块的导入签名，当前入口没有用到的导入也需要授权。回调返回非零会触发 HostError，宿主必须自行限制其耗时与外部副作用。
3. 用 `tyle_call` 调用 `pub fn`。每次使用独立的运行时和堆，开启运行中回收。复用模块、工作区和授权。不能跨调用保存脚本引用。需要跨次状态和自定义分配器时使用 [Rust API](../../docs/BINDINGS.md)。
4. 对每个成功创建的句柄调用一次 `tyle_free`。同一时间只能有一个线程使用它。所有回调都必须在返回前完成，不允许重入同一句柄或跨 ABI 抛出异常、longjmp。

## 由宿主驱动异步任务

[C++ 工作线程示例](tests/async.cpp) 将查询转交给 std::async，收到回复后在 VM 所在线程交付 `Result<str,i64>`。[C 事件循环测试](tests/task.c) 演示 select 竞速、超时预算、取消、过期请求和 defer 清理。

```tyl
#[suspend] import fn lookup(key: str) -> Result<str, i64>;

pub fn title(key: str) -> str {
    match lookup(key) {
        .Ok(value) => "Editor: " + value,
        .Err(_) => "unknown",
    }
}
```

1. 用 `tyle_grant_suspend` 绑定挂起导入。参数类型、结果类型和 fuel 成本的约定与同步绑定一致。若通过同步 `tyle_call` 执行到挂起请求，将返回 WouldBlock，宿主的 start 不会执行。
2. 用 `tyle_begin` 提交公开函数、参数和总 fuel。参数在返回前复制。首次 `tyle_resume` 才执行脚本及检查授权。每个句柄同时只允许一次调用。执行期间禁止改授权、注册类型或发起新的顶层调用。
3. 宿主调用 `tyle_resume(vm, instructions, &out, &error)`。分片只限制本次执行的逻辑指令数，不能补充 fuel，也无法中断正在执行的宿主回调。根据下表决定下一步。
4. start 收到请求 ID 和临时参数。复制需要保留的数据，安排外部工作后返回零。非零表示拒绝请求，触发 HostError。任何回调内都不能重入同一个句柄。工作线程只能传递自有数据和请求 ID，整个调用期间的 VM 操作和销毁都要回到发起线程。
5. 请求完成后调用 `tyle_complete(vm, id, &reply, &error)`。可以乱序完成。成功只写回结果，下一次 resume 继续执行。回复在返回前复制，经过独立临时堆和有界消息快照。快照最多 65,536 个节点（含内联槽位）和 64 MiB 数据。传 NULL 表示宿主失败，错误结果类型也会终止任务组，两者均报告原请求位置。可恢复的业务错误用脚本 Result 的 Err 传递。
6. `tyle_cancel` 主动取消整组，释放句柄时也会清理未完成任务。select 失败分支的未完成请求以及随整组结束而放弃的请求都会通知可选的 cancel 回调。已完成的请求不会收到该通知。宿主自行停止外部工作，迟到或重复的 ID 返回 TYLE_INVALID，不改变活跃任务。保持回调及其上下文有效直至释放结束。

| resume 状态 | 处理方式 |
|---|---|
| TYLE_OK | 已结束，读取 out 中的返回值 |
| TYLE_YIELDED | 脚本主动让出，读取 out，未带值时为 TYLE_VOID |
| TYLE_PAUSED | 仍可执行，由事件循环安排下一次 resume |
| TYLE_WAITING | 等待外部完成或取消，无需反复轮询 |
| TYLE_TRAP | 任务组已失败，读取 error，可重新 begin |
| TYLE_INVALID | 检查参数和当前调用状态 |
| TYLE_PANIC | 仅允许释放句柄 |

out 中的借用数据要在下一次操作前复制。成功和调度状态均不写入错误信息。

## 结构体、枚举与集合

用 `tyle_type` 注册脚本中的具名数据类型。注册使用具体名字，例如 `Item`、`Vec<Item>`、`Array<i64,2>` 和 `Result<Option<i64>,str>`。嵌套的具名类型也要分别注册。相同句柄重复查询得到相同标签。切换句柄或重新编译后必须重新查询，不能持久化标签。内建类型继续用头文件的常量。

下面的 C 片段调用 `pub fn read(p: Point) -> i64`，其中脚本声明 `struct Point { x: i64, y: i64 }`。

```c
uint32_t point;
TyleError error = {0};
TyleValue result = {0};
if (tyle_type(vm, "Point", 5, &point, &error) != TYLE_OK)
    return 1;
TyleValue coords[] = {
    {.tag = TYLE_I64, .bits = 20},
    {.tag = TYLE_I64, .bits = 22},
};
TyleValue arg = {point, 0, (const uint8_t *)coords, 2};
if (tyle_call(vm, "read", 4, &arg, 1, 1000, &result, &error) != TYLE_OK)
    return 1;
```

聚合值的 data 指向对齐的 TyleValue 数组，len 是直接子值数量。以下规则同样适用于 `tyle_grant` 回调。

| 类型 | bits | 子值 |
|---|---|---|
| struct、元组 | 0 | 声明顺序的字段 |
| enum | 从 0 开始的变体序号 | 只传当前变体的载荷 |
| Option | Some 为 0，None 为 1 | Some 有一个子值，None 没有 |
| Result | Ok 为 0，Err 为 1 | 一个成功值或错误值 |
| Vec、Array | 0 | 按下标排列，Array 长度须匹配 |
| Map | 0 | 按迭代顺序交替传键和值，len 是键值对数的两倍，禁止重复键 |

只允许可传递的数据类型。Ref、闭包、接口、opaque 及包含它们的聚合类型不能注册。宿主能看到所有传递的字段，应用应单独设计边界类型。跨语言转换按值复制，嵌套返回缓冲区的有效期与顶层结果相同。需要保留结果时递归复制子数组和字节内容，浅拷贝 TyleValue 不延长生命周期。

每个方向的一组参数或一个返回值最多 48 层、65,536 个节点、64 MiB 文本和字节内容。重复引用按出现次数计算。超过限制返回 HeapLimit。输入内存仍由宿主保证可读且合法。脚本堆预算独立生效，回调额外计算及内存开销由宿主限制。

## 值与错误

将 TyleValue 全部字段清零后按头文件填入。整数写入低位补码，浮点用 memcpy 复制 IEEE 位模式，bool 只接受 0 和 1。type 的 bits 为内建或已注册的类型标签。str 和 atom 必须是 UTF-8，bytes 可为任意字节。输入使用指针和字节长度，可含零字节。调用返回的字符串和字节由句柄持有，在下一次调用或释放前复制。回调参数仅在回调期间有效。可以直接返回传入的值，另行提供的结果缓冲区必须存活到外层调用结束。

同步调用返回 TYLE_OK 时读取结果。失败时读取可选 TyleError。message 为最多 255 字节的 UTF-8 文本，以零结尾。start 和 end 为源码字节半开区间，未知时均为零。编译错误包含诊断码，运行时错误包含 Trap 名称。TYLE_PANIC 后仅允许释放句柄。

宿主必须提供有效、对齐、完整初始化且符合头文件别名约定的内存。FFI 无法防止悬空指针、重复释放和宿主越界访问。可展开的 Rust panic 在入口捕获，进程中止、栈溢出、系统 OOM 和外部代码错误不在恢复保证内。处理不可信代码仍需进程隔离和系统资源限制。
