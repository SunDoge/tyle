# 测试与验收

[文档目录](README.md) · [项目首页](README.zh-CN.md)

在仓库根目录运行下列命令。构建环境见[从源码运行](cli.md)。

## 工作区与 CLI

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --workspace --release
cargo run -q -p tyle-cli -- check examples/types.tyl
cargo run -q -p tyle-cli -- run examples/types.tyl
cargo run -q -p tyle-cli -- run examples/sum.tyl
cargo run -q -p tyle-cli -- run --fuel 1 examples/sum.tyl
```

最后一条预期退出 2 并报告 T001 OutOfFuel。扩展验收可执行 `cargo test --workspace --all-features`、`./scripts/measure.sh` 和 `./scripts/compare.py`。同机对照使用 `./scripts/luau.py` 和 `./scripts/quickjs.py`。

[运行时边界与资源限制](RUNTIME.md) 说明内存、回收、权限和未覆盖的安全边界。当前版本是实验性实现，不承诺生产级隔离、稳定 ABI 或磁盘字节码兼容性。

## 属性测试和模糊测试

`cargo test --workspace` 会运行 [proptest 属性测试](../crates/compiler/tests/properties.rs)。一项通过宿主传入完整范围的 i64，用 Rust 的受检算术对照脚本的计算结果和首个 Trap。另一项根据两条分支各自写过的寄存器集合预测验证结果，并对通过验证的模块执行两个分支。单独复跑可指定每项的用例数和随机种子。

```sh
PROPTEST_CASES=2048 PROPTEST_RNG_SEED=42 cargo test --locked -p tyle-compiler --test properties
```

[cargo-fuzz](../fuzz/Cargo.toml) 使用独立工作区。普通构建无需安装 nightly 或 cargo-fuzz。首次使用时安装工具，随后从仓库根目录运行。

```sh
rustup toolchain install nightly
cargo install cargo-fuzz --locked
RUNS=100000 SEED=42 ./scripts/fuzz.sh
```

可在脚本后加 `compile` 或 `verify` 单跑一个目标。默认每个目标 10,000 次。

- [compile](../fuzz/fuzz_targets/compile.rs) 用 examples 作为种子，直接输入字节，覆盖 UTF-8 检查、解析、类型检查、降低和验证。脚本限制输入为 4 KiB。
- [verify](../fuzz/fuzz_targets/verify.rs) 从分支、回边和递归种子变异出最多 128 条指令。通过验证后分别传入两个布尔值，每次调用限制为 256 fuel、8 帧和 64 个 Slot。四字节分组仅用于生成测试数据。当前使用固定函数签名和寄存器类型，不覆盖全部原生操作和宿主能力。

增量语料保存在 `fuzz/corpus/`。已有语料会影响随机探索顺序，复现崩溃时使用保存的输入，如 `cargo +nightly fuzz run compile fuzz/artifacts/compile/<文件名>`。可用 `cargo +nightly fuzz tmin compile <路径>` 缩小样本，再把触发条件加入常规回归测试。
