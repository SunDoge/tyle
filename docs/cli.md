# 从源码运行 Tyle

[文档目录](README.md) · [项目首页](../README.md)

以下命令均从仓库根目录运行。首次使用可以先按[快速上手](../README.md#快速上手)构建 CLI。

使用 Rust 2024 edition 和 Rust 1.100 或以上工具链，实测 rustc 1.100.1。编译器和 VM 等核心 crate 禁止 unsafe Rust，独立的 tyle-ffi 在 C ABI 边界处理裸指针。Cargo.lock 固定依赖版本。

使用可选的 [C AOT 后端](aot.md) 可通过 `tyle aot` 生成 C 源码或调用 Zig CC 构建原生程序。

`tyle run examples/output.tyl` 在 stdout 写出 `你好，Tyle!`，在 stderr 写出 `status: ok`。CLI 的 run 和 test 提供这两条流，check 不执行输出。main 返回 void 时没有额外返回值行，其他类型仍在脚本输出后打印。使用 `--profile` 时注意 stderr 还包含性能信息。

原生 CLI 默认按需自动增量回收，无需配置。运行 `tyle run --profile 文件.tyl` 可以在 stderr 的 JSON 中查看总回收次数 `collections`、增量回收步数 `incremental_steps` 和回收耗时 `collection_ns`。

`max_collection_ns` 是最长单次回收耗时，`full_collections` 是完整回收次数。`incremental_cells`、`incremental_edges`、`max_incremental_cells` 和 `interrupted_steps` 分别记录增量扫描的对象数、处理的边槽数、单步最多扫描对象数和软时限中断次数。`stack_scan_units` 是栈扫描计费量，`gc_fuel` 是自动回收预扣总量。`dispatch_bytes` 只统计模块的指令流及宽指令表。

使用 [tyle inspect](inspect.md) 可以在构建时提取宿主调用、资源与翻译键，按入口生成 Rust 绑定。

开发版的 `tyle cache dir` 显示[用户级模块缓存](../MODULES.md#用户级模块缓存)目录。运行 `tyle fetch` 后可用 `tyle vendor` 将锁定的 Git 依赖放入项目，便于离线构建。

开发版 CLI 使用 `usage-rs` 声明子命令和参数。运行 `tyle --help` 查看可用命令，运行 `tyle bundle --help` 查看[按入口裁剪源码](../MODULES.md#按入口裁剪源码)选项。单值选项重复会报 E400，`--entry` 等列表选项可以重复。

## 示例与预期结果

```sh
cargo build --locked -p tyle-cli
target/debug/tyle check examples/types.tyl
target/debug/tyle run examples/pipeline.tyl      # 42
target/debug/tyle run examples/clarity.tyl       # 42
target/debug/tyle run examples/types.tyl         # true
target/debug/tyle run examples/sum.tyl           # 45
target/debug/tyle run examples/numbers.tyl       # 9007199254740993
target/debug/tyle run examples/widths.tyl        # true
target/debug/tyle run examples/build.tyl         # 7
target/debug/tyle run examples/json.tyl          # 37
target/debug/tyle run examples/try.tyl           # Ada: unknown
target/debug/tyle run examples/containers.tyl    # 42
target/debug/tyle run examples/pure.tyl          # 38
target/debug/tyle run examples/iterators.tyl     # 18
target/debug/tyle run examples/loops.tyl         # 42
target/debug/tyle run examples/search.tyl        # 67
target/debug/tyle run examples/gui.tyl           # 42
target/debug/tyle run examples/window.tyl        # 608
target/debug/tyle run examples/inference.tyl     # 42
cargo run -q -p tyle-compiler --example build_rule
cargo run -q -p tyle-compiler --example host_widget
cargo run -q -p tyle --example bindings
cargo run -q -p tyle-cli -- run examples/closures.tyl  # 42
cargo run -q -p tyle-cli --features wasm -- run --wasm examples/build.tyl
```

[构建规则](../examples/rule.tyl) 要求 CppInfo 和声明动作的权限。普通 CLI 会拒绝它。[Rust 示例宿主](../crates/compiler/examples/build_rule.rs) 提供两项授权，调用后打印 `compile sdk/include/input.cpp`，不会执行命令。也可用 [AOT Rust 宿主](aot.md#rust-构建规则宿主)链接同一份规则。

[开发工具](../TOOLING.md)包含 `tyle fmt`、`tyle test` 和 `tyle lsp`。用 `tyle test examples/schema.tyl` 运行[编译期构造 User 和纯函数校验](../SCHEMA.md)的示例。

## 命令、退出码与诊断

| 接口 | 约定 |
| --- | --- |
| `tyle --version`、`tyle --help` | 显示版本或可用命令 |
| `tyle check [--json] PATH` | 允许无 main 的库模块。成功静默退出 |
| `tyle run [--fuel N] [--wasm] PATH` | 零参数 main，默认 1,000,000 fuel。仅构建时启用 wasm 功能才接受 --wasm |
| `tyle test [--fuel N] [PATH]` | 逐项执行入口包的测试 |
| `tyle fmt [--check] [PATH ... \| -]`、`tyle lsp` | 格式化与编辑器服务 |
| 退出 0 / 1 | 成功 / 输入 E001–E003、解析 E1xx、语义 E2xx、验证或后端 E3xx 出错 |
| 退出 2 / 3 | 运行失败 / 参数错误 E400 |

check 和 run 将诊断写入 stderr，遇第一个错误即停。文本行列从 1 开始，列按 Unicode 标量计数。JSON 每行一个对象，字段为 `file`、`code`、`message`、`start`、`end`，区间为 UTF-8 字节偏移 [start, end)。缺少位置时为 [0, 0)。CLI 打印整数、浮点数、布尔值、类型名或文本。二进制和聚合值可由宿主通过堆接口读取。

## 运行时 Trap

| Trap 码 | 原因 |
| --- | --- |
| T000–T003 | 工作区分配、OutOfFuel、StackLimit、SlotLimit |
| T004–T007 | 签名不符、找不到函数、除零、算术溢出 |
| T008–T012 | 变体错误、堆上限、atom 上限、无效句柄、越界或缺少键 |
| T013–T015 | 权限不足、解码错误、宿主错误 |
| T016–T017 | 宿主分配失败、并发任务上限 |
| T018 | 同步调用遇到可挂起导入 |
| T019 | defer 登记上限 |
