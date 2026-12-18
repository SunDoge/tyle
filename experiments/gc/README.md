# Tyle GC 实验 · 2026-12-18

结论是让 Anvix 继续使用每包一次的短生命周期 VM。复用 VM 的宿主可以先试按存活量调整回收间隔。有严格尾延迟要求时，值得继续验证增量标记清扫。实验独立于主工作区，未替换 VM 的堆或修改默认行为。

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

本次环境为 Intel Core Ultra 9 285K，Linux x86_64，rustc 1.100.1，release、thin LTO、单 codegen unit、strip。Tyle 基线 d322be7，Anvix 4c5d859。每项取七个新进程各列中位数，不固定 CPU 频率。计时排除编译。独立的内存测量只运行一次，原始表每轮复用同一组内存读数。归档见 [汇总](results/summary.txt)、[堆数据](results/churn.csv)、[Anvix 数据](results/anvix.csv)。复跑写入 target/results。

## Anvix 单次构建

用真实 SDK、模块导入和三个 BUILD.tyl 的 build 函数。每个文件编译一次，两种配置分别预热 100 次，测 1,000 次。复用 Slot 和 Frame，每次新建和销毁 VM，使用与 Anvix 相同的 64 MiB、524,288 对象和 1,600 万 fuel 上限。测试入口在脚本内构造固定 Linux release 上下文，核对返回数组长度。未包含 Rust 绑定转换、规则展开及构建执行。这里仅比较 Tyle VM 的自动 GC 开关。

| 文件 | 规则 | 默认关闭 P50 / P99 µs | 开启 P50 / P99 µs | 开启后回收次数 |
| --- | ---: | ---: | ---: | ---: |
| examples/tyle/BUILD.tyl | 3 | 1.72 / 1.76 | 2.23 / 2.28 | 1 |
| release/BUILD.tyl | 1 | 1.16 / 1.21 | 1.16 / 1.21 | 0 |
| BUILD.tyl | 13 | 7.91 / 8.10 | 16.31 / 16.80 | 4 |

根包返回时，自动 GC 将尚未释放的对象数从 134 降至 132，堆保留容量从 27,088 降至 23,008 字节。短生命周期内收益有限。该结论仅针对能在给定内存额度内完成的样本。

## 长生命周期堆

每轮替换环形根表的 1 或 8 行，每行新建四个字符串和一个父对象。每个场景 4,096 轮，批次结束后提供一个安全点。末尾强制完成回收，断言剩余对象数量并读取全部保留字符串。初始化、最后强制回收、验证和析构不计入轮耗时。

- current 通过 Tyle 的 Runtime::collect_if_needed 检查增长量。每批 8 行产生 40 个对象，超过现行最多 32 个对象的触发阈值。每批 1 行另测较低的分配速率。
- adaptive 仍调用同一个全堆回收器。首次阈值 256 个对象，之后每新增 clamp(存活对象数, 256, 4096) 个对象或 256 KiB 载荷就回收一次。载荷按本实验的固定行结构计数。没有处理接近堆上限的提前回收，不能直接照搬为通用策略。
- gc-arena 0.7.0 使用原生 Gc、Box&lt;str&gt; 和四元素数组，每轮 mutate_root 一次，按默认债务调用 collect_debt。其指标按对象数调度，字符串的外部分配也在内存测量范围内。

下表每批 8 行，每个字符串 64 字节。轮 P99 包含分配、更新和回收。GC P99 仅统计实际调用回收的安全点，增量步骤与完整周期的工作量不同。峰值为 allocation-counter 记录的单线程最大同时在用分配字节数，包括容器容量，排除计时样本缓冲区和输入文本。进程 RSS、分配器内部碎片另计。

| 保留行 | 策略 | 总时间 ms | 轮 P99 µs | GC P99 µs | 回收步骤数 | 峰值 KiB |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 8 | current | 4.23 | 1.07 | 0.53 | 4096 | 17 |
| 8 | adaptive | 2.85 | 1.59 | 1.14 | 585 | 59 |
| 8 | gc-arena | 3.98 | 1.66 | 1.35 | 2427 | 51 |
| 128 | current | 69.15 | 21.88 | 21.35 | 4096 | 135 |
| 128 | adaptive | 3.98 | 6.51 | 6.28 | 257 | 262 |
| 128 | gc-arena | 3.35 | 2.03 | 1.74 | 2826 | 172 |
| 1024 | current | 626.72 | 172.19 | 171.57 | 4096 | 1025 |
| 1024 | adaptive | 10.40 | 167.50 | 182.58 | 47 | 1526 |
| 1024 | gc-arena | 3.83 | 3.72 | 3.06 | 2608 | 1341 |

保留 1,024 行时，current、adaptive、gc-arena 的分配调用分别为 60、65、294,924。调度调整大幅减少全堆扫描的次数，但单次压缩仍有尖峰。小根集上现有策略的尾延迟和峰值内存更低。每批 1 行及 1 KiB 字符串的对照见汇总。

仅含两种 Tyle 策略的实验程序为 401,200 字节，同时链接 gc-arena 和对应实验代码后为 410,800 字节，增加 9,600 字节。此差值只适用于这个实验程序。

## 决策边界

堆实验对比相同逻辑对象图的两种实现。Tyle 路径包含带代际的句柄、动态类型校验和堆上限，gc-arena 路径使用静态类型和直接引用。计时没有覆盖 VM 栈扫描和 fuel。不能将速度比解释成替换 Tyle GC 后的整机加速比。

如果继续评估，先为相同 VM 指令流实现实验后端，验证 8 字节 Slot、跨回收的宿主强弱引用、暂停任务、固定工作区和宿主 allocator、OOM 恢复及确定性 fuel。增量步骤的 P99 不能作为最坏停顿保证。参考 [gc-arena 0.7.0](https://docs.rs/gc-arena/0.7.0/gc_arena/arena/struct.Arena.html)。
