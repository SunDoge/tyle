# Tyle GC 实验 · 2026-12-18

长生命周期 VM 可以选择 Tyle 自研的增量回收。大根集上，它缩短了回收步骤的尾延迟，峰值内存也低于 gc-arena。Anvix 每包创建的短生命周期 VM 建议继续关闭自动 GC。gc-arena 仅链接到独立实验程序，主工作区没有新增依赖。默认回收策略保持不变。

## 复现

在 Tyle 仓库根目录执行。需要 Rust、Cargo 和 Python 3。只运行堆实验时省略 Anvix 参数即可。可选的 Anvix 实验读取本地源码，调用该仓库已构建的可信 CLI 导出 SDK，未执行规则声明的动作。

```sh
cargo fmt --manifest-path experiments/gc/Cargo.toml -- --check
cargo clippy --manifest-path experiments/gc/Cargo.toml --locked --all-features --all-targets -- -D warnings
python3 experiments/gc/run.py --runs 7
# 如有相邻 Anvix 仓库
(cd ../anvix && cargo build --locked --release -p anvix --target-dir target)
taskset -c 3 python3 experiments/gc/run.py --runs 7 --stack --anvix ../anvix
```

本次环境为 Intel Core Ultra 9 285K，Linux x86_64，rustc 1.100.1，release、thin LTO、单 codegen unit、strip。堆和栈对照使用 b565944，体积对照从首次接入增量 GC 之前的 192f323 起算，Anvix 4c5d859。每项取七个新进程各列中位数，绑定逻辑 CPU 3，不固定 CPU 频率。计时排除编译。独立的内存测量只运行一次，原始表每轮复用同一组内存读数。归档见 [汇总](results/summary.txt)、[堆数据](results/churn.csv)、[Anvix 数据](results/anvix.csv)。复跑写入 target/results。

## Anvix 单次构建

用真实 SDK、模块导入和三个 BUILD.tyl 的 build 函数。每个文件编译一次，三种配置分别预热 100 次，测 1,000 次。复用 Slot 和 Frame，每次新建和销毁 VM，使用与 Anvix 相同的 64 MiB、524,288 对象和 1,600 万 fuel 上限。测试入口在脚本内构造固定 Linux release 上下文，核对返回数组长度。未包含 Rust 绑定转换、规则展开及构建执行。这里仅比较 Tyle VM 的三种配置。

| 文件 | 规则 | 默认关闭 P50 / P99 µs | 自动全量 P50 / P99 µs | 自动增量 P50 / P99 µs |
| --- | ---: | ---: | ---: | ---: |
| examples/tyle/BUILD.tyl | 3 | 1.45 / 1.58 | 2.08 / 2.35 | 1.53 / 1.58 |
| release/BUILD.tyl | 1 | 0.86 / 0.98 | 0.88 / 1.00 | 0.91 / 0.94 |
| BUILD.tyl | 13 | 6.88 / 7.45 | 14.19 / 15.95 | 8.04 / 8.87 |

根包上全量回收 4 次，增量执行 1 步，分别减少了 2 和 3 个对象。三个模式返回时的保留容量依次为 24,784、20,704、24,784 字节。

## VM 栈扫描

[stack.rs](src/bin/stack.rs) 递归到第 49 帧，在最深层循环 4,000 次切分、拼接字符串。每个进程预热 4 次，取之后 21 次调用的中位数。每次调用均执行 166 步 GC。下表是 VM 内置计时器记录的单次调用累计回收时间，包含根扫描与清扫，排除编译、初始化和脚本其余执行时间。

| 每帧额外 i64 参数 | b565944 每帧槽数 | P0 每帧槽数 | [原版](results/stack-b565944.csv) µs | [P0](results/stack.csv) µs |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 9 | 10 | 158.24 | 159.82 |
| 96 | 105 | 106 | 1,151.12 | 184.03 |

分开复用引用和数字临时槽，在本例每帧多用一个槽。数字密集场景的累计 GC 时间下降 84%，无额外参数时变化很小。复测栈基线时，在 b565944 的单独检出目录放入本版的 experiments/gc/Cargo.toml、run.py 和 src/bin/stack.rs，使用相同命令。无 Anvix 仓库时可用 `--stack` 单独追加栈测试。Linux 之外请去掉 taskset 或改用相应平台的 CPU 绑定方式。

## 长生命周期堆

每轮替换环形根表的 1 或 8 行，每行新建四个字符串和一个父对象。每个场景 4,096 轮，批次结束后提供一个安全点。末尾强制完成回收，断言剩余对象数量并读取全部保留字符串。初始化、最后强制回收、验证和析构不计入轮耗时。

- current 通过 Tyle 的 Runtime::collect_if_needed 检查增长量。每批 8 行产生 40 个对象，超过现行最多 32 个对象的触发阈值。每批 1 行另测较低的分配速率。
- adaptive 仍调用同一个全堆回收器。首次阈值 256 个对象，之后每新增 clamp(存活对象数, 256, 4096) 个对象或 256 KiB 载荷就回收一次。载荷按本实验的固定行结构计数。没有处理接近堆上限的提前回收，不能直接照搬为通用策略。
- incremental 使用 `rt.heap.enable_incremental_gc()` 和 `rt.collect_if_needed(&roots)`。根据分配和回收数量把每步清扫预算调整在 64～512 个单元之间，每步最多处理 1,024 个出边字段，根扫描另计。堆内引用计数、空闲块复用和全量回退见[运行时协议](../../RUNTIME.md#内存和回收协议)。
- gc-arena 0.7.0 使用原生 Gc、Box&lt;str&gt; 和四元素数组，每轮 mutate_root 一次，按默认债务调用 collect_debt。其指标按对象数调度，字符串的外部分配也在内存测量范围内。

下表保留 1,024 行，每批 8 行，每串 64 字节。轮 P99 包含分配、更新和回收。GC P99 仅统计执行回收的安全点，单步与完整周期的工作量不同。峰值为 allocation-counter 记录的单线程最大同时在用分配字节数，包括容器容量，排除计时样本缓冲区和输入文本。进程 RSS、分配器内部碎片另计。

| 模式 | 总耗时 ms | 轮 P99 µs | GC P99 µs | GC 步数 | 峰值字节 | 分配次数 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| current | 623.91 | 171.25 | 170.63 | 4,096 | 949,702 | 53 |
| adaptive | 10.15 | 167.50 | 179.72 | 47 | 1,579,940 | 59 |
| incremental | 4.93 | 2.79 | 2.31 | 1,365 | 1,150,632 | 55 |
| gc-arena | 3.92 | 3.70 | 2.92 | 2,608 | 1,373,048 | 294,924 |

该场景自研方案比 gc-arena 总耗时多 26%，峰值少 16%，GC 步骤 P99 低 21%。分配差异也包含对象布局的影响，Tyle 复用连续池，gc-arena 实验为每串单独分配 Box。

与[同核复测的 b565944](results/churn-b565944.csv) 相比，自研增量模式的 GC P99 从 2.962 降至 2.305 µs，峰值从 1,364,952 降至 1,150,632 字节，分配从 61 次降至 55 次。总耗时从 4.71 上升到 4.93 ms。1.1 MiB、60 次分配和 12 KiB 链接增量目标达成，总耗时 3.8 ms 和 GC P99 2 µs 目标尚未达成。

本轮保留 Cell 本体和完整代际。64 位平台上，每个对象的两份 usize 索引合并为一份 u32，索引开销从 16 降至 4 字节。空闲编号与标记、排序临时表共享预留容量。分页载荷池的几何增长倍率从 1.5 调到约 4/3，减少闲置空间，某些场景需要更多次扩容。该调整也影响全量回收模式。

保留 128 行时，结论随负载变化。

- 每批 8 行、1 KiB 字符串，自研方案和 gc-arena 总耗时分别为 6.33 和 9.98 ms。
- 每批只换 1 行、64 字节字符串，自研方案的 GC P99 为 1.21 µs，gc-arena 为 0.32 µs。
- CSV 中 string_bytes 为 0 表示每轮按步长 53 循环取 1～127 字节，每批 8 行。自研方案和 gc-arena 的 GC P99 分别为 1.24 和 1.95 µs，峰值分别为 229,158 和 180,600 字节。尺寸分组缓解碎片，内存仍有优化空间。

## 链接体积

在 192f323 和当前工作树分别执行以下命令，使用主工作区 release 配置。

```sh
cargo build --locked --release -p tyle-vm --example minimal
strip -o /tmp/tyle-minimal target/release/examples/minimal
wc -c /tmp/tyle-minimal
size -A /tmp/tyle-minimal | grep '^.text'
```

最小宿主 strip 后从 739,144 增至 744,600 字节（+5,456），.text 从 541,552 增至 544,496 字节（+2,944）。独立 churn 实验程序仅含 Tyle 时为 415,736 字节，加入 gc-arena 和测试路径后为 425,248 字节。两组差值都包含链接器和优化影响。

## 决策边界

堆实验对比相同逻辑对象图的两种实现。Tyle 路径包含带代际的句柄、动态类型校验和堆上限，gc-arena 路径使用静态类型和直接引用。计时没有覆盖 VM 栈扫描和 fuel。不能将速度比解释成替换 Tyle GC 后的整机加速比。

如果继续评估，先为相同 VM 指令流实现实验后端，验证 8 字节 Slot、跨回收的宿主强弱引用、暂停任务、固定工作区和宿主 allocator、OOM 恢复及确定性 fuel。增量步骤的 P99 不能作为最坏停顿保证。参考 [gc-arena 0.7.0](https://docs.rs/gc-arena/0.7.0/gc_arena/arena/struct.Arena.html)。
