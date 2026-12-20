# Tyle 与 GDScript 的执行时间

2026-12-20，Linux x86-64，Intel Core Ultra 9 285K，绑定逻辑 CPU 2。Tyle 使用 d11c109 加工作区改动，Rust 1.100.1，Cargo release。Godot 使用官方 4.3.stable.official.77dcf97d8 Linux x86-64 Release 导出模板，以 headless 模式运行 GDScript，检查 OS.is_debug_build() 为 false。

从仓库根目录运行，最后一个参数指向解压后的 Godot 4.3 导出模板。原始样本写入 experiments/jit/target/godot。

```sh
cargo build --locked --release -p tyle-cli
for i in 1 2 3; do
  SKIP_STARTUP=1 CPU=2 python3 experiments/jit/godot/compare.py /path/to/templates/linux_release.x86_64 > "run-$i.txt"
done
```

每次调用 100,000 次迭代。每个进程跑 31 轮，丢弃首轮。每轮先预热一次，再计时连续 5 次并取均值。每个进程取 30 轮的中位数，再取三个独立进程中位数的中位数，单位为微秒。每次运行会覆盖原始样本，三次汇总见 [optimized.txt](optimized.txt)。优化前 VM 数据来自 [results.txt](results.txt) 的单次进程，混合运算另用优化前的可执行文件跑了一次。

所有引擎均校验返回值，计时排除源码和 JIT 编译。Tyle 每次调用提供一亿 fuel，保留预算检查。GDScript 标注函数参数、返回值和循环变量，Dictionary 采用 Godot 4.3 的动态键值。

| 负载 | 优化前 VM | 当前 VM | GDScript | Cranelift |
|---|---:|---:|---:|---:|
| 整数分支 | 2252.19 | 83.97 | 1525.90 | 77.53 |
| f64 乘加 | 2161.44 | 111.86 | 1112.00 | 122.42 |
| 整数求和 | 26.09 | 26.51 | 951.30 | 46.46 |
| 整数加法与位运算 | 13900.44 | 1468.72 | 1341.20 | 63.73 |
| 双参数加法函数调用 | 3369.47 | 1298.55 | 4460.30 | 52.81 |
| 128 项字典，轮询前 16 键 | 15116.26 | 2842.48 | 2887.70 | — |
| 128 项字典，轮询全部键 | 28774.69 | 2723.75 | 2880.30 | — |

前三项命中 VM 循环特化，加法调用也有短叶函数快速路径。混合运算 `x = (x + i) ^ (x & mask)` 走通用循环分发，VM 比 GDScript 多用约 9.5% 时间。Cranelift 可内联受限的单层调用，字典仍由 VM 执行。

字典计入建表和十万次读取。Tyle 用不可变 Map 的 put，GDScript 用 Dictionary 赋值。Tyle 按需为一个活跃 Map 建哈希索引，保留原有 fuel 计费，空间不足时可回退到线性查询。全键轮询的三次 VM 中位数为 2.72、6.43、2.72 ms，波动原因未定位。两项字典测试的中位数接近，无法据此判定稳定领先。以上微基准不涵盖渲染、GUI 更新或跨语言回调。

## 历史启动测量（本次未复测）

单独测量从启动进程到打印 42 并退出的墙钟时间，丢弃首次后取 11 次中位数。Tyle CLI 为 1.75 ms，Godot headless 为 1632.05 ms。另在不绑核的情况下复测 5 次中位数，分别为 0.78 ms 和 1591.70 ms。Godot 包含整个引擎的启动和退出，本机的秒级延迟原因未定位。该项不能用来估算脚本编译或嵌入式调用速度。
