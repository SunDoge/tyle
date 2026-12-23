# Tyle 的可选 Cranelift 实验

2026-12-19，基于 Tyle `35cfa56` 和本分支的 JIT 改动。基准是独立 Cargo workspace，直接调用 [tyle-jit](../../crates/jit) 后端，不包含高层 Rust 绑定的分发开销。默认构建和 CLI 不链接 Cranelift。

## 接入

应用使用 [Host::jit](../../docs/BINDINGS.md#可选-jit-引擎) 选择入口。底层调用与验证见[双路径宿主](examples/timing.rs)和[差分测试](../../crates/jit/tests/equivalence.rs)。

- 当前版本支持 i64、f64、bool，最多 16 个参数、128 个虚拟寄存器和 1,024 条展开后的指令。支持常量、移动、算术、比较、取负、跳转、返回和 i64 的按位与、或、异或及取反。可内联一层最多 32 条指令、只读形参、末尾单一返回的直线标量函数。内联前的调用和返回都计费，保留被调用函数的陷阱位置。转换、无法内联的调用、堆操作、宿主导入、任务和挂起均回退。已降低为循环的直接尾递归可以编译。[GDScript 对比](godot/README.md)包含本轮改动后的实测。
- 整数保留全部 64 位，检查溢出与除零。浮点运算沿用 VM 的 NaN 规范化。按原 IR 对每条指令扣 1 fuel，分支目标和可能触发 Trap 的算术操作之后划分计费段。若余额不足，段中此前的指令无外部副作用且不会 Trap，可直接定位首个无预算的 PC。执行失败返回原指令的源码区间。
- 仅 [native.rs](../../crates/jit/src/cranelift/native.rs) 放开 unsafe，负责原生函数指针、调用和可执行内存回收。ABI 只接收固定缓冲区地址与 fuel，寄存器由 Cranelift 分配。Program 释放时销毁机器码。代码生成器及其依赖均属于信任边界。未限制编译时间、JIT 内存总量或原生栈，不提供异步时间片、调试器、VM profiling 或跨平台安全保证。未审计恶意输入。只在 Linux x86-64 上验证。

## 测量

Intel Core Ultra 9 285K，Linux x86-64，绑定逻辑 CPU 2。Rust 1.100.1，Cargo release，Cranelift 0.136.7 speed，g++ 14.2.0 -O3，Luau [658989e](https://github.com/luau-lang/luau/tree/658989e5a686c2983fc47bbf28c20a4733aef232) Release。Luau 采用 number 标注，优化级别 2，类型信息级别 1。每次检查原生代码生成成功、绑定了 1 个目标函数且原生执行已开启。

每个组合单独启动进程，31 轮各自重新编译并首次调用，然后在同一实例上再调用 5 次。排除首轮，取后 30 轮的中位数。热调用每轮先取 5 次均值。每次传入同样的运行时参数，脚本从内存编译，不计读文件时间。每轮核对输出。原始汇总保留进程首次编译、首次调用、热调用 P95 和代码字节数，见 [10 万次](results.txt) 与 [1,000 次](results-short.txt)。

### 每次调用 100,000 次迭代，耗时单位为微秒

| 实现 | 整数分支 | 浮点乘加 | 整数求和 |
|---|---:|---:|---:|
| Tyle VM | 2173.52 | 2048.19 | 26.60 |
| Tyle Cranelift | 77.99 | 123.24 | 45.95 |
| Luau VM | 572.47 | 410.12 | 362.82 |
| Luau Native | 213.76 | 241.73 | 186.68 |
| Rust | 41.52 | 111.30 | 28.81 |

各函数返回 89、95162.85341514850733802、4999950013。Luau number 的整数运算始终在精确表示范围内。Rust 开启溢出检查。只有 Tyle 两条路径检查 fuel。求和命中 VM 的 [Reduction](../../crates/vm/src/reduction.rs) 特化，跳过逐条分发。JIT 直接翻译原始验证 IR。这些微基准不能预测 GUI、GC、容器或宿主调用的性能。

### 从源码到可执行函数，耗时单位为微秒

| 实现 | 整数分支 | 浮点乘加 | 整数求和 |
|---|---:|---:|---:|
| Tyle VM | 11.97 | 8.45 | 8.02 |
| Tyle Cranelift | 310.47 | 216.80 | 184.56 |
| Luau VM | 7.39 | 5.63 | 5.04 |
| Luau Native | 31.89 | 24.14 | 22.31 |
| rustc 生成目标文件 | 15806.50 | 16763.50 | 14954.60 |

Tyle VM 计至验证完成。JIT 包含前端、验证、新建 JITModule、生成和发布机器码。两者均不计 VM 工作区分配。Luau 包含新建状态、编译、加载、执行返回闭包的顶层代码和可选 CodeGen。rustc 每个样本启动外部进程并输出单函数 .o，11 次取中位数，不计链接。它衡量离线构建，不能直接与进程内编译器比较。results 文件中 Rust 运行时编译和代码区字段的 0 表示不适用。

短负载每次 1,000 轮，用额外编译耗时除以单次热调用节省的时间估算，整数分支约需 15 次调用，浮点乘加约需 10 次。首次启动更贵，简单求和在两种长度下均应留在解释器。

### 去符号的完整宿主

| 宿主 | 文件字节 | .text 字节 |
|---|---:|---:|
| Tyle VM | 2,041,536 | 1,618,752 |
| Tyle VM + Cranelift | 6,958,984 | 5,598,560 |
| Luau VM | 1,164,872 | 897,476 |
| Luau Native | 2,078,224 | 1,694,084 |
| Rust | 374,816 | 267,190 |

同一宿主启用 Cranelift 后增加 4,917,448 字节，Luau CodeGen 增加 913,352 字节。Tyle 和 Luau 都包含各自前端及 VM，Rust 包含三种已编译负载。动态系统库及运行时生成的机器码不在文件大小内。三种负载对应的 Cranelift 代码分别为 504、352、276 字节。Luau Native 报告 776、648、611 字节。代码字节数不含页内碎片和编译器内存。

## 复现

需要 Linux、Rustup、Cargo、Python 3、GNU size、Git、CMake、Ninja 和 g++。首次构建会下载上述固定提交的 Luau。已有同一提交的干净 checkout 时可设置 LUAU_DIR 为其绝对路径。CPU 可换成进程允许运行的任意逻辑核。每轮 CSV 写入 target/compare。

```sh
cargo test --locked -p tyle -p tyle-jit --features tyle/jit-cranelift
cargo test --locked --release -p tyle -p tyle-jit --features tyle/jit-cranelift
cd experiments/jit
cargo fmt -- --check
cargo clippy --locked --release --features jit --all-targets -- -D warnings
./build.sh
CPU=2 python3 run.py
CPU=2 N=1000 python3 run.py
```
