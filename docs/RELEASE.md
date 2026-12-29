# Tyle · 构建与发布

版本号取自工作区 Cargo.toml。此版本采用 Rust 2024，最低工具链声明为 Rust 1.100。验证平台为 Linux x86_64，rustc 1.100.1。

## 快速体验

Git 标签是 CLI 和 Rust crate 的共同版本。GitHub Release 提供版本说明。按 [README](README.zh-CN.md#快速上手) 从标签安装 CLI，或从同一标签检出示例并编译。升级时将 CLI 和各 Rust crate 的 tag 一起更新，提交宿主 Cargo.lock。需要未发布的功能时可在 Cargo.toml 固定完整 rev，安装 CLI 时也使用同一个 `--rev`。

在源码目录中用已安装的 `tyle` 执行示例。

```sh
tyle --version
tyle run examples/quickstart.tyl
tyle test examples/quickstart.tyl
tyle run examples/project
tyle run --fuel 1 examples/sum.tyl
```

依次应显示版本、42、两项测试通过、42，最后一条以退出码 2 报 T001 OutOfFuel。CLI 默认仅授权标准输出和标准错误，依赖宿主的示例应从源码工作区运行。

## 源码约定

[Tyle Core 1.0](stability.md)定义跨版本保持兼容的源码子集，适用于 0.x 发行版。[语言手册](LANGUAGE.md)记录当前语法。重点是静态类型、明确的求值顺序、可恢复错误与宿主 Trap 分离。本文列出默认交付面。

- `fn`、`let mut`、`pub`、`impl`、结构化 `interface`。局部类型可推导，函数返回类型省略时为 void。无隐式数值转换或真值转换。
- 定宽整数和浮点、不可变 UTF-8 文本、元素为 u8 的 bytes、结构体、元组、封闭枚举和穷尽匹配。枚举可按预期类型构造，例如 `.Ok(user)`。支持短路逻辑、整数位运算、复合赋值、Option、Result、try、显式捕获闭包、迭代器和标记的尾随块。
- `type` 同时用于类型值和静态类型声明。`#[pure]` 约束效果，静态类型声明要求编译期成功求值。可直接写 `type B = with_field(A, "y", i64);`。普通元组和函数类型别名不消耗类型求值次数。模块及局部 `const`，即使未使用也必须在编译期求值成功。
- 宿主控制能力、堆、执行工作区、fuel 与任务驱动。defer 只登记同步 void 导入，每组最多 16 项，每项至多 4 个参数。
- [项目](MODULES.md)使用 tyle.toml 和 Git 锁文件。[工具](TOOLING.md)包含 check、run、test、fmt 与单文件 LSP。默认 CLI 不包含 Wasm。

## 兼容性和限制

这是 0.x 源码基线。建议固定工具链与依赖版本。Rust 绑定、C ABI、内部 IR、计费细节和诊断文本仍可能调整。可选的 `bytecode` 仅用于同一构建产生的可信制品，格式不稳定。C/C++ 接口、Wasmi 后端和 Plico 示例各自独立验证。Wasm 后端不支持协作任务。寄存器 VM 默认启用增量 GC。完整 Schema DSL、运行时创建类型、调试器和性能分析器不属于本次发布。

类型检查、验证器和 fuel 无法保证生产级隔离。宿主需控制外部操作和系统资源，编译 OOM、宿主崩溃与进程级超时未覆盖。恶意代码需要额外进程隔离。尚未完成独立安全审计、远程 Git 传输实测或 GUI 数小时稳定性测试。

## 从源码验证

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-features --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --workspace --locked --all-features
cargo test --workspace --locked --all-features --release
./scripts/test-ffi.sh
cargo test --locked --manifest-path gui/Cargo.toml
RUNS=10000 ./scripts/fuzz.sh
./scripts/release.sh
(cd target/dist && sha256sum -c SHA256SUMS)
```

脚本针对 Linux、GNU tar、C11 编译器、Python 3 和已缓存的 Rust 依赖。先制作源码归档，再解压构建本机 CLI，执行示例并生成校验和。额外构建带 aot 功能的 CLI，生成 C 和 Rust 绑定并运行规则宿主。分发的 CLI 仍使用默认功能。源码包包含工作区级集成测试和示例，独立 crate 不附依赖上级目录的测试夹具。模糊测试还需要 nightly 与 cargo-fuzz。

## 对外分发前

维护者需确认项目许可证、第三方分发声明、发布渠道与仓库地址。公开发布 Rust 包前还需确认包名和账号权限。当前运行 `scripts/release.sh` 只生成本地候选包。版本标签和 GitHub Release 由下方的工作流创建。

## Web 预览

源码包附带 [Web 独立构建及测试说明](../web/README.md)。CLI 发行包不包含站点或 npm 包。

## Git 版本管理

[release-plz 配置](../release-plz.toml) 使用 Git-only 模式。向 main 推送后，[CI](../.github/workflows/ci.yml) 的五项检查全部通过才会调用[发布工作流](../.github/workflows/release-plz.yml)，为同一提交发布版本并维护 `release-plz-tyle` 分支的版本 PR。生成版本更新后如 Cargo.toml 有变化，会再次测试更新后的工作区。PR 和手动运行 CI 都不会触发发布。需在 GitHub Actions 设置中允许工作流创建 PR，并允许工作流写入版本标签。保留 `release-plz-` 分支前缀给版本 PR 使用。

- 首次合并版本 PR 生成 `v0.1.0`。后续根据 Conventional Commits 更新共享版本、精确依赖、锁文件和根目录 CHANGELOG.md。所有 crate 由 tyle-cli 统一创建一个标签。
- 版本 PR 标题和提交信息使用 `chore(release): vX.Y.Z`。正文从根目录 CHANGELOG.md 提取对应版本的完整章节，缺少该章节或内容为空时工作流会报错。运行 `python3 scripts/release-pr-body.py X.Y.Z` 可预览正文。
- 合并前检查版本、变更记录和发布说明。独立的 Web、GUI、fuzz、GC 和 JIT 实验项目只同步路径依赖锁文件，单独修改这些项目不会触发根工作区升版。
- 合并版本 PR 后，tyle-cli 为工作区创建一个 GitHub Release，名称与标签均为 `vX.Y.Z`，发布说明来自根目录 CHANGELOG.md。不发布到 crates.io，也不上传二进制附件。手动构建候选包仍使用 `./scripts/release.sh`。
- 在带完整标签的干净临时克隆中运行 `./scripts/prepare-release.sh` 可预览文件变化。脚本依赖 jq 和 release-plz 0.4.3。上次共享标签中缺少的 crate 在本轮按首次发布处理，下一次共享标签包含这些 crate 后自动恢复常规比较。
