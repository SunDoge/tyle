# Tyle

Tyle 是用 Rust 实现的静态强类型嵌入式脚本语言。源码使用 `.tyl` 扩展名。编译器先检查类型，再由独立验证器检查指令，默认在寄存器 VM 上执行。宿主决定可调用的能力、内存和执行预算。

[网站开发](website/README.md) · [文档目录](docs/README.md) · [Core 1.0 兼容性](docs/stability.md) · [语言约定](docs/LANGUAGE.md) · [Rust 绑定](docs/BINDINGS.md) · [AOT 与 Rust 互调](docs/aot.md) · [C/C++ 嵌入](crates/ffi/README.md) · [版本说明](docs/RELEASE.md)

## 快速上手

Tyle 通过 Git 标签分发，需要 Rust 1.100 或更高版本。安装已发布的 CLI 并查看版本。

```sh
cargo install --locked --git https://github.com/SunDoge/tyle.git --tag v0.3.0 tyle-cli
tyle --version
```

Rust 宿主可以在 Cargo.toml 中固定同一个标签。

```toml
[dependencies]
tyle = { git = "https://github.com/SunDoge/tyle.git", tag = "v0.3.0" }
```

体验当前开发版的 [Anvix 路径依赖与单文件分发](docs/MODULES.md#打包离线源码)时，在本仓库根目录构建。

```sh
cargo build --release --locked -p tyle-cli
target/release/tyle --version
target/release/tyle run examples/quickstart.tyl    # 42
target/release/tyle test examples/quickstart.tyl   # 2 passed, 0 failed
```

[完整示例](examples/quickstart.tyl)使用接口和 `Result` 计算分数，并测试负分和正常输入。下面的[类型值示例](examples/types.tyl)展示如何把类型作为参数和返回值传递。

```tyle
fn select(flag: bool, a: type, b: type) -> type {
    if flag { return a; }
    return b;
}

fn main() -> bool {
    let t = select(false, bool, i64);
    return t == type_of(42);
}
```

运行 `target/release/tyle run examples/types.tyl` 输出 `true`。

也可用 Anvix 管理构建。运行 `anvix run :tyle -- run examples/quickstart.tyl` 执行脚本，`anvix test :tests` 运行 Rust 工作区测试，`anvix run //website:dev` 启动[本地网站](website/README.md)。

## 继续阅读

| 目标 | 文档 |
| --- | --- |
| 运行脚本、管理依赖 | [CLI 与诊断](docs/cli.md) · [模块与 Git 依赖](docs/MODULES.md) |
| 学习语法和类型系统 | [语言导览](docs/language-tour.md) · [示例目录](examples/) |
| 在应用中嵌入 Tyle | [嵌入指南](docs/embedding.md) · [C/C++](crates/ffi/README.md) · [浏览器与 Node.js](web/README.md) |
| 构建 GUI | [Plico 桌面示例](gui/README.md) · [异步网络面板](docs/experiments/plico/UPDATES.md) |
| 开发和验证 | [测试与验收](docs/testing.md) · [性能测量](docs/MEASUREMENTS.md) |

当前版本不承诺生产级隔离、稳定 ABI 或磁盘字节码兼容性。运行不可信脚本前请阅读[运行时安全边界](docs/RUNTIME.md#安全边界)。

## 许可证

Tyle 使用 [Apache License 2.0](LICENSE)。
