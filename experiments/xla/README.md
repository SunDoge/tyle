# 从 Tyle 逐元素函数到 XLA CPU

```rust
#[elementwise]
pub fn update(weight: f32, gradient: f32) -> f32 {
    weight - 0.125f32 * gradient
}
```

属性声明同一个标量函数可独立应用到每个元素。宿主启用 `tyle/jit-xla` 并在自己的 `Compiler` 注册 `Xla { lanes: 4096 }`。普通 Tyle 调用仍执行标量函数，批量执行由宿主显式提交。未注册该扩展时属性会报错。XLA 可以融合浮点操作，通用输入不保证与 VM 逐位一致。

[编译器扩展](../../crates/jit/src/xla.rs) 读取验证后的寄存器指令，按每次写入重新编号，生成 StableHLO 的 MLIR 文本。[Rust 宿主](main.rs) 用 RXLA 的 `rxla-xla-proto` 配置一个副本和一个分区，通过 `rxla-pjrt` 编译一次、重复执行。仅示例宿主依赖本地 RXLA，不需要 Python、pliron、Cranelift 或独立 LLVM 工具链。

## 复现

在 Tyle 仓库根目录运行。前两条命令无需 RXLA 或插件。

```sh
cargo test --locked -p tyle --features jit-xla --test xla
cargo test --locked --workspace --all-features
export RXLA_DIR="$HOME/code/projects/rxla"
export PJRT_PLUGIN_PATH="$HOME/.cache/rxla/plugins/zml-202609101243.20.1.7ca6884ea2cb/libzml_cpu.so"
experiments/xla/run.sh
```

脚本在 target/xla-host 下生成独立 Cargo 清单。2026-12-19 在 Linux x86-64、RXLA ab86724834fcde9eb8111d3c2115f6807248eeaf 和上述 CPU 插件上验证。对固定梯度做三轮 SGD 更新，每轮将全部 4096 个输出与标量 VM 逐个比较，12288 个值全部相等。示例每轮回传数据以便验证，没有测量训练吞吐量。

## 边界

- 仅支持公开的直线 f32 计算，包含常量、复制、取负、加减乘除。1–16 个同形输入、单输出、1–1048576 个元素，最多 128 个寄存器、1024 条指令。条件分支、函数调用和其他类型由扩展拒绝。尚无矩阵乘法、归约、自动微分或 GPU 测试。
- 宿主调用 `Kernel::check` 检查参数和本次预算，成本为元素数乘标量指令数。共享预算由宿主扣除 `Kernel::fuel()`。此检查无法中断原生计算，也不限制 XLA 编译时间、设备内存或驱动行为。
- 插件是宿主选择的可信原生代码，ABI 不匹配或无效配置可能终止进程。仅用于受信实验。扩展本身不加载动态库，脚本无法指定插件路径。
