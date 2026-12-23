# Tyle 静态分析库实验

在仓库根目录执行

```sh
cd experiments/analysis
cargo test --release --locked
cargo run --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
cargo fmt --check
```

这是独立的 Cargo workspace。实验通过 `compile_ir` 和 `inspect::analyze` 读取脚本，没有执行 Tyle 函数或宿主调用。终端的 `error[policy::network]` 是故意生成的示例诊断，实验成功时进程退出码为 0。

## 检查内容

给定 `fetch` 需要网络、`read` 需要文件读取权限，计算每个函数传递需要的权限。遇到调用边就把被调用方的权限传播给调用方，直到集合不再变化。现有 inspect 已经能计算入口可达的宿主函数，这里额外计算每个函数的结果，包括不可达函数。

[policy.tyl](policy.tyl) 中 load 和 retry 相互递归。main、load、retry 需要网络，只有 unused 需要读文件。使用 codespan-reporting 0.13.1 将第一处可达 fetch 的 UTF-8 字节区间渲染到第 6 行第 16 列。测试还覆盖重复边、重复种子、独立节点和多种权限。

## 一次本地测量

Linux x86_64，Intel Core Ultra 9 285K，rustc 1.100.1，Cargo release。每项先核对排序后的全部结果，然后测 11 组，每组 100 次，取组内单次均值的中位数，单位 µs。含从整数边表构图、推导、输出排序与释放。排除编译、inspect、名称编号和诊断渲染。

| 负载 | 嵌套 Vec | 连续邻接表 CSR | petgraph 0.8.3 | Datafrog 2.0.1 |
|---|---:|---:|---:|---:|
| policy，3 边 2 条直接权限 | 0.081 | 0.055 | 0.097 | 0.171 |
| 链，255 边 1 条直接权限 | 8.214 | 2.907 | 3.495 | 16.849 |
| 二叉树，255 边 128 条直接权限 | 10.390 | 4.940 | 5.285 | 8.028 |

两组大负载由程序生成 Tyle 源码后编译。petgraph 对每个权限的虚拟根做 DFS，Datafrog 用递归 join，两个手写实现共享工作栈算法。这个规模下 petgraph 接近 CSR，且比逐节点分配 Vec 更快。若只需要两种权限的传递，手写遍历足够。需要更多图算法时可选 petgraph。Datafrog 值得在多关系推理任务中另测。

## 限制

仅覆盖单文件、两种已知宿主调用和直接调用图。示例策略固定检查 main 并展示一个位置。未覆盖动态调用、导入作为入口、跨文件位置映射或未知宿主权限，不能用于授权。实测只代表这三种短任务，未评估增量更新、完整 lint 框架或编辑器延迟。实验依赖不进入生产 CLI 或 VM。
