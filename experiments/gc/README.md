# Tyle GC 实验 · 2026-12-18

寄存器 VM 现在默认开启自动增量回收。大根集上，它缩短了回收步骤的尾延迟，峰值内存也低于 gc-arena。Anvix 每包创建的短生命周期 VM 建议继续关闭自动 GC。gc-arena 仅链接到独立实验程序，主工作区没有新增依赖。下表保留测量当时的数据，各基准显式区分回收策略。

## 复现

在 Tyle 仓库根目录执行。需要 Rust、Cargo 和 Python 3。默认运行堆和分配测试。传入 --stack 可追加栈测试，--anvix 可追加构建规则测试。可选的 Anvix 实验读取本地源码，调用该仓库已构建的可信 CLI 导出 SDK，未执行规则声明的动作。

```sh
cargo fmt --manifest-path experiments/gc/Cargo.toml -- --check
cargo clippy --manifest-path experiments/gc/Cargo.toml --locked --all-features --all-targets -- -D warnings
python3 experiments/gc/run.py --runs 7
# 如有相邻 Anvix 仓库
(cd ../anvix && cargo build --locked --release -p anvix --target-dir target)
taskset -c 4 python3 experiments/gc/run.py --runs 7 --stack --anvix ../anvix
```

本次环境为 Intel Core Ultra 9 285K，Linux x86_64，rustc 1.100.1，release、thin LTO、单 codegen unit、strip。优化前使用 7378a7a，体积对照从首次接入增量 GC 之前的 192f323 起算，Anvix 4c5d859。每项取七个新进程各列中位数，绑定逻辑 CPU 4，不固定 CPU 频率。计时排除编译。独立的内存测量只运行一次，原始表每轮复用同一组内存读数。归档见 [汇总](results/summary.txt)、[堆数据](results/churn.csv)、[Anvix 数据](results/anvix.csv)。复跑写入 target/results。

## Anvix 单次构建

用真实 SDK、模块导入和三个 BUILD.tyl 的 build 函数。每个文件编译一次，三种配置分别预热 100 次，测 1,000 次。复用 Slot 和 Frame，每次新建和销毁 VM，使用与 Anvix 相同的 64 MiB、524,288 对象和 1,600 万 fuel 上限。测试入口在脚本内构造固定 Linux release 上下文，核对返回数组长度。未包含 Rust 绑定转换、规则展开及构建执行。这里仅比较 Tyle VM 的三种配置。

| 文件 | 规则 | 关闭自动回收 P50 / P99 µs | 自动全量 P50 / P99 µs | 自动增量 P50 / P99 µs |
| --- | ---: | ---: | ---: | ---: |
| examples/tyle/BUILD.tyl | 3 | 1.43 / 1.58 | 2.04 / 2.30 | 1.49 / 1.68 |
| release/BUILD.tyl | 1 | 0.84 / 0.94 | 0.86 / 0.97 | 0.89 / 0.95 |
| BUILD.tyl | 13 | 6.76 / 7.38 | 14.32 / 15.93 | 7.98 / 8.65 |

根包三种模式返回时的保留容量依次为 24,784、20,704、24,784 字节。

## 分配热路径

[独立分配测试](src/bin/allocate.rs) 分别创建 64 字节字符串和引用四个已有字符串的数组。预热 16 批，随后测量 1,024 批，每批 256 次分配，每批后执行增量回收。计时只覆盖分配循环，校验和 GC 在计时范围外。表中按总耗时除以 262,144 计算每次分配的平均耗时。

| 操作 | [7378a7a](results/allocate-7378a7a.csv) ns | [本次](results/allocate.csv) ns |
| --- | ---: | ---: |
| text64 | 11.68 | 11.10 |
| array4 | 20.13 | 14.63 |

数组在全部验证和内存申请成功后，直接根据已验证的输入记录引用。长度已知的拼接、切片、数组更新可以直接写入合适的空闲块。分配失败时不会留下部分增加的引用计数。

## VM 栈和完整调用

[stack.rs](src/bin/stack.rs) 递归到第 49 帧，在最深层循环 4,000 次切分、拼接字符串。开启 VM profiling，每个进程预热 4 次，取之后 21 次调用的中位数。每次执行 166 步 GC。调用耗时包含 GC，排除编译和 VM 构造。

| 额外 i64 参数 | [原版](results/stack-7378a7a.csv) 调用 µs | [本次](results/stack.csv) 调用 µs | 原版累计 GC µs | 本次累计 GC µs |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 1025.19 | 959.93 | 159.50 | 157.80 |
| 96 | 1064.75 | 994.04 | 184.23 | 182.49 |

复测旧版时，在 7378a7a 的单独检出目录复制本版 experiments/gc 下的 run.py、src/bin/allocate.rs 和 src/bin/stack.rs，运行相同命令并去掉 --anvix 参数。没有 taskset 时可省略 CPU 绑定。更早的对照见[首轮堆数据](results/churn-b565944.csv)与[栈数据](results/stack-b565944.csv)。

## 长生命周期堆

每轮替换环形根表的 1 或 8 行，每行新建四个字符串和一个父对象。每个场景 4,096 轮，批次结束后提供一个安全点。末尾强制完成回收，断言剩余对象数量并读取全部保留字符串。初始化、最后强制回收、验证和析构不计入轮耗时。

- current 通过 Tyle 的 Runtime::collect_if_needed 检查增长量。每批 8 行产生 40 个对象，超过现行最多 32 个对象的触发阈值。每批 1 行另测较低的分配速率。
- adaptive 仍调用同一个全堆回收器。首次阈值 256 个对象，之后每新增 clamp(存活对象数, 256, 4096) 个对象或 256 KiB 载荷就回收一次。载荷按本实验的固定行结构计数。没有处理接近堆上限的提前回收，不能直接照搬为通用策略。
- incremental 使用 `rt.heap.enable_incremental_gc()` 和 `rt.collect_if_needed(&roots)`。根据分配和回收数量把每步清扫预算调整在 64～512 个单元之间，每步最多处理 1,024 个出边字段，根扫描另计。堆内引用计数、空闲块复用和全量回退见[运行时协议](../../docs/RUNTIME.md#内存和回收协议)。
- gc-arena 0.7.0 使用原生 Gc、Box&lt;str&gt; 和四元素数组，每轮 mutate_root 一次，按默认债务调用 collect_debt。其指标按对象数调度，字符串的外部分配也在内存测量范围内。

下表保留 1,024 行，每批 8 行，每串 64 字节。轮 P99 包含分配、更新和回收。GC P99 仅统计执行回收的安全点，单步与完整周期的工作量不同。峰值为 allocation-counter 记录的单线程最大同时在用分配字节数，包括容器容量，排除计时样本缓冲区和输入文本。进程 RSS、分配器内部碎片另计。

| 模式 | 总耗时 ms | 轮 P99 µs | GC P99 µs | GC 步数 | 峰值字节 | 分配次数 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| current | 623.67 | 171.33 | 170.81 | 4,096 | 949,702 | 53 |
| adaptive | 9.80 | 166.27 | 180.99 | 47 | 1,579,940 | 59 |
| [旧版 incremental](results/churn-7378a7a.csv) | 4.95 | 2.80 | 2.31 | 1,365 | 1,150,632 | 55 |
| incremental | 4.33 | 2.65 | 2.30 | 1,365 | 1,150,632 | 55 |
| gc-arena | 3.88 | 3.51 | 2.88 | 2,608 | 1,373,048 | 294,924 |

增量模式的总耗时比 7378a7a 缩短 12.5%。与 gc-arena 相比，总耗时高 11.5%，峰值内存低 16.2%，GC 步骤 P99 低 20.2%。分配差异包含对象布局的影响，Tyle 复用连续池，gc-arena 实验为每串单独分配 Box。CSV 中 string_bytes 为 0 表示每轮按步长 53 循环取 1～127 字节。

保留 128 行时，结论随负载变化。

| 每批行数和字符串长度（字节） | 自研总耗时 ms | gc-arena 总耗时 ms | 自研 GC P99 µs | gc-arena GC P99 µs |
| --- | ---: | ---: | ---: | ---: |
| 1 行，64 | 0.51 | 0.50 | 1.26 | 0.31 |
| 8 行，64 | 3.25 | 3.38 | 1.18 | 1.77 |
| 8 行，1024 | 5.80 | 10.07 | 0.79 | 2.19 |
| 8 行，变长 | 3.38 | 4.01 | 1.27 | 1.92 |

## 链接体积

在 192f323 和当前工作树分别执行以下命令，使用主工作区 release 配置。

```sh
cargo build --locked --release -p tyle-vm --example minimal
strip -o /tmp/tyle-minimal target/release/examples/minimal
wc -c /tmp/tyle-minimal
size -A /tmp/tyle-minimal | grep '^.text'
```

最小宿主 strip 后从 739,144 增至 750,888 字节（+11,744），.text 从 541,552 增至 548,800 字节（+7,248）。与 7378a7a 的 744,600 字节相比，本轮增加 6,288 字节。独立 churn 实验程序仅含 Tyle 时为 415,536 字节，加入 gc-arena 和测试路径后为 425,040 字节。两组差值都包含链接器和优化影响。

## 决策边界

堆实验对比相同逻辑对象图的两种实现。Tyle 路径包含带代际的句柄、动态类型校验和堆上限，gc-arena 路径使用静态类型和直接引用。计时没有覆盖 VM 栈扫描和 fuel。不能将速度比解释成替换 Tyle GC 后的整机加速比。

如果继续评估，先为相同 VM 指令流实现实验后端，验证 8 字节 Slot、跨回收的宿主强弱引用、暂停任务、固定工作区和宿主 allocator、OOM 恢复及确定性 fuel。增量步骤的 P99 不能作为最坏停顿保证。参考 [gc-arena 0.7.0](https://docs.rs/gc-arena/0.7.0/gc_arena/arena/struct.Arena.html)。

## 寄存器 VM 微基准 · 2026-12-19

本节使用早期宽指令表实现。下节记录改用 AUX 后的结果。

Intel Core Ultra 9 285K，x86_64-unknown-linux-gnu，rustc 1.100.1，Cargo release。固定 CPU 0。编译与栈分配在计时外。每次调用使用独立 VM，开启 profiling，预热 5 次后取 50 次耗时的下中位数，再取 3 轮的中位数。基线取 698c025，显式开启自动与增量回收，使用同一组源码，去掉旧版没有的统计字段。表中时间是每次运行整个脚本的微秒数。

| 负载 | 698c025 | 当前默认 | 紧凑指令 | 默认 / 紧凑指令字节 |
| --- | ---: | ---: | ---: | ---: |
| 调用 20,000 次加一函数 | 464.17 | 250.47 | 246.08 | 96 / 56 |
| 建 128 项 Map，重复查同一键 5,000 次 | 1877.84 | 493.10 | 495.20 | 280 / 148 |
| 拼接空串 5,000 次 | 282.47 | 199.00 | 197.51 | 152 / 84 |
| 字符串分割和读取 4,000 次 | 997.21 | 1011.64 | 1019.63 | 192 / 104 |

最后一项默认格式比基线慢约 1.4%，三轮共 150 个样本中观测到最长单次回收 5.56 微秒。这个值不能推断真实窗口帧时间。前几项专门覆盖可内联小函数、重复键命中与空串复用，随机查询和一般拼接不具备同样收益。指令字节数不含原始 IR、常量、存活表、堆和可执行文件。紧凑格式在这些程序上共从 720 字节减至 392 字节，耗时没有一致优势，保持可选。

```sh
cargo build --release -p tyle-compiler --example vm_timing
taskset -c 0 target/release/examples/vm_timing
cargo build --release -p tyle-compiler --example vm_timing --features tyle-vm/compact-bytecode
taskset -c 0 target/release/examples/vm_timing
```

## IR 压缩与 AUX 实验 · 2026-12-19

同一台机器，固定 CPU 0。生成 256 个数值函数，源码 57,380 字节。使用独立的 `module_memory` 进程预热一次后统计编译返回时仍持有的 Rust 堆分配请求字节数，包含模块元数据、IR、指令和常量。释放模块后核对净分配归零。源码已预先读入，栈、分配器内部开销、RSS 与编译峰值均未计入。编译耗时使用无分配计数器的 `compile_timing`，包含验证和可选压缩，每轮预热后取 101 次的中位数，表中列出 3 轮中位数。

| 配置 | 指令流 B | 模块保留 B | 编译 μs | sum.tyl 保留 B | containers.tyl 保留 B | closures.tyl 保留 B |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 8 字节 | 34,816 | 619,158 | 1,813.92 | 2,028 | 7,990 | 7,649 |
| 8 字节 + 压缩 IR | 34,816 | 279,190 | 1,844.13 | 940 | 6,038 | 6,129 |
| 4 字节 + AUX | 17,408 | 603,798 | 1,834.83 | 1,980 | 7,834 | 7,549 |
| 4 字节 + AUX + 压缩 IR | 17,408 | 263,830 | 1,883.04 | 892 | 5,882 | 6,029 |

沿用上节的执行负载与采样方法。每次脚本执行耗时单位为微秒。微基准有硬件和调度噪声，几个百分点的差异需要结合目标应用复测。

| 配置 | 小函数 | Map | 空串 | 分割 | 四项指令总字节 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 8 字节 | 227.94 | 479.57 | 183.54 | 976.53 | 720 |
| 8 字节 + 压缩 IR | 227.00 | 478.24 | 188.68 | 981.89 | 720 |
| 4 字节 + AUX | 257.03 | 476.83 | 189.25 | 983.81 | 364 |
| 4 字节 + AUX + 压缩 IR | 256.23 | 487.89 | 198.36 | 1,002.13 | 364 |

默认的 `Host::load` 采用 8 字节指令与压缩 IR。复现四组配置可从仓库根目录执行以下命令，替换 `--functions 256` 为脚本路径可测单个样例。

```bash
for feature in "" "--features tyle-vm/compact-bytecode"; do
  cargo build --release -p tyle-compiler --example vm_timing --example module_memory --example compile_timing $feature
  for ir in "" "--compact-ir"; do
    taskset -c 0 target/release/examples/module_memory --functions 256 $ir
    taskset -c 0 target/release/examples/compile_timing --functions 256 $ir
    taskset -c 0 target/release/examples/vm_timing $ir
  done
done
```
