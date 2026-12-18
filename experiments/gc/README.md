# Tyle GC 实验 · 2026-12-18

长生命周期 VM 可以选择 Tyle 自研的增量回收。大根集上，它缩短了回收步骤的尾延迟，峰值内存与 gc-arena 接近。Anvix 每包创建的短生命周期 VM 建议继续关闭自动 GC。gc-arena 仅链接到独立实验程序，主工作区没有新增依赖。默认回收策略保持不变。

## 复现

在 Tyle 仓库根目录执行。需要 Rust、Cargo 和 Python 3。只运行堆实验时省略 Anvix 参数即可。可选的 Anvix 实验读取本地源码，调用该仓库已构建的可信 CLI 导出 SDK，未执行规则声明的动作。

```sh
cargo fmt --manifest-path experiments/gc/Cargo.toml -- --check
cargo clippy --manifest-path experiments/gc/Cargo.toml --locked --all-features --all-targets -- -D warnings
python3 experiments/gc/run.py --runs 7
# 如有相邻 Anvix 仓库
(cd ../anvix && cargo build --locked --release -p anvix --target-dir target)
python3 experiments/gc/run.py --runs 7 --anvix ../anvix
```

本次环境为 Intel Core Ultra 9 285K，Linux x86_64，rustc 1.100.1，release、thin LTO、单 codegen unit、strip。改动前的 Tyle 基线 192f323，Anvix 4c5d859。每项取七个新进程各列中位数，不固定 CPU 频率。计时排除编译。独立的内存测量只运行一次，原始表每轮复用同一组内存读数。归档见 [汇总](results/summary.txt)、[堆数据](results/churn.csv)、[Anvix 数据](results/anvix.csv)。复跑写入 target/results。

## Anvix 单次构建

用真实 SDK、模块导入和三个 BUILD.tyl 的 build 函数。每个文件编译一次，三种配置分别预热 100 次，测 1,000 次。复用 Slot 和 Frame，每次新建和销毁 VM，使用与 Anvix 相同的 64 MiB、524,288 对象和 1,600 万 fuel 上限。测试入口在脚本内构造固定 Linux release 上下文，核对返回数组长度。未包含 Rust 绑定转换、规则展开及构建执行。这里仅比较 Tyle VM 的三种配置。

| 文件 | 规则 | 默认关闭 P50 / P99 µs | 自动全量 P50 / P99 µs | 自动增量 P50 / P99 µs |
| --- | ---: | ---: | ---: | ---: |
| examples/tyle/BUILD.tyl | 3 | 1.72 / 1.77 | 2.29 / 2.44 | 1.81 / 2.02 |
| release/BUILD.tyl | 1 | 1.19 / 1.42 | 1.18 / 1.30 | 1.25 / 1.32 |
| BUILD.tyl | 13 | 7.91 / 8.62 | 17.10 / 21.22 | 7.91 / 9.62 |

根包上全量回收 4 次，增量执行 1 步，两者都只减少了 2 个对象。三个模式返回时的保留容量依次为 27,088、23,008、27,088 字节。

## 长生命周期堆

每轮替换环形根表的 1 或 8 行，每行新建四个字符串和一个父对象。每个场景 4,096 轮，批次结束后提供一个安全点。末尾强制完成回收，断言剩余对象数量并读取全部保留字符串。初始化、最后强制回收、验证和析构不计入轮耗时。

- current 通过 Tyle 的 Runtime::collect_if_needed 检查增长量。每批 8 行产生 40 个对象，超过现行最多 32 个对象的触发阈值。每批 1 行另测较低的分配速率。
- adaptive 仍调用同一个全堆回收器。首次阈值 256 个对象，之后每新增 clamp(存活对象数, 256, 4096) 个对象或 256 KiB 载荷就回收一次。载荷按本实验的固定行结构计数。没有处理接近堆上限的提前回收，不能直接照搬为通用策略。
- incremental 使用 `rt.heap.enable_incremental_gc()` 和 `rt.collect_if_needed(&roots)`。每步最多清扫 512 个单元、处理 1,024 个出边字段，根扫描另计。堆内引用计数、空闲块复用和全量回退见[运行时协议](../../RUNTIME.md#内存和回收协议)。
- gc-arena 0.7.0 使用原生 Gc、Box&lt;str&gt; 和四元素数组，每轮 mutate_root 一次，按默认债务调用 collect_debt。其指标按对象数调度，字符串的外部分配也在内存测量范围内。

下表保留 1,024 行，每批 8 行，每串 64 字节。轮 P99 包含分配、更新和回收。GC P99 仅统计执行回收的安全点，单步与完整周期的工作量不同。峰值为 allocation-counter 记录的单线程最大同时在用分配字节数，包括容器容量，排除计时样本缓冲区和输入文本。进程 RSS、分配器内部碎片另计。

| 模式 | 总耗时 ms | 轮 P99 µs | GC P99 µs | GC 步数 | 峰值字节 | 分配次数 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| current | 631.68 | 173.18 | 172.53 | 4,096 | 1,050,000 | 60 |
| adaptive | 10.53 | 170.09 | 181.49 | 47 | 1,562,472 | 65 |
| incremental | 4.76 | 3.56 | 3.03 | 1,365 | 1,364,952 | 61 |
| gc-arena | 3.87 | 3.94 | 3.20 | 2,608 | 1,373,048 | 294,924 |

该场景自研方案比 gc-arena 总耗时多 23%，峰值少 0.6%，GC 步骤 P99 低 5%。与 0cf4d11 的 256 单元窗口相比，512 单元窗口使峰值从 1,562,472 降至 1,364,952 字节，GC 步骤 P99 从 1.86 升至 3.03 µs。分配差异也包含对象布局的影响，Tyle 复用连续池，gc-arena 实验为每串单独分配 Box。

保留 128 行时，结论随负载变化。

- 每批 8 行、1 KiB 字符串，自研方案和 gc-arena 总耗时分别为 6.36 和 10.17 ms。
- 每批只换 1 行、64 字节字符串，自研方案的 GC P99 为 2.00 µs，gc-arena 为 0.46 µs。
- CSV 中 string_bytes 为 0 表示每轮按步长 53 循环取 1～127 字节，每批 8 行。自研方案和 gc-arena 的 GC P99 分别为 1.26 和 1.80 µs，峰值分别为 231,840 和 180,600 字节。尺寸分组缓解碎片，内存仍有优化空间。

## 链接体积

在 192f323 和当前工作树分别执行以下命令，使用主工作区 release 配置。

```sh
cargo build --locked --release -p tyle-vm --example minimal
strip -o /tmp/tyle-minimal target/release/examples/minimal
wc -c /tmp/tyle-minimal
size -A /tmp/tyle-minimal | grep '^.text'
```

最小宿主 strip 后从 739,144 增至 747,040 字节（+7,896），.text 从 541,552 增至 547,696 字节（+6,144）。独立 churn 实验程序仅含 Tyle 时为 414,944 字节，加入 gc-arena 和测试路径后为 424,472 字节。两组差值都包含链接器和优化影响。

## 决策边界

堆实验对比相同逻辑对象图的两种实现。Tyle 路径包含带代际的句柄、动态类型校验和堆上限，gc-arena 路径使用静态类型和直接引用。计时没有覆盖 VM 栈扫描和 fuel。不能将速度比解释成替换 Tyle GC 后的整机加速比。

如果继续评估，先为相同 VM 指令流实现实验后端，验证 8 字节 Slot、跨回收的宿主强弱引用、暂停任务、固定工作区和宿主 allocator、OOM 恢复及确定性 fuel。增量步骤的 P99 不能作为最坏停顿保证。参考 [gc-arena 0.7.0](https://docs.rs/gc-arena/0.7.0/gc_arena/arena/struct.Arena.html)。
