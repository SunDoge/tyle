# 静态扫描与按需绑定

`tyle inspect` 接受单文件或项目目录。它编译并分析验证过的寄存器 IR，不调用脚本入口或宿主函数。源码要包含导入声明。使用 `Host` 的项目可以先用 `Host::sdk()` 导出声明。使用自定义编译器扩展的项目可直接把 `extension::Compiler::compile_ir` 的结果交给 `tyle_compiler::inspect::analyze`。

```sh
tyle inspect examples/inspect.tyl --json --rules examples/inspect.json
tyle inspect examples/inspect.tyl --entry debug_upload --json --rules examples/inspect.json
tyle inspect examples/project --json
```

默认入口为 `main` 和全部公开函数。重复传入 `--entry NAME` 可以指定完整入口集合，记得包含由宿主调用的事件和生命周期函数。指定入口不会改变函数可见性。没有默认入口时仍能查看声明与引用，生成绑定和裁剪需要至少一个入口。

加上 `--docs` 会在报告中附加 [API 文档](TOOLING.md#查询-api-文档)数组 `docs`。它按源码列出声明，不按入口可达性筛选，不能与 `--bindings` 同时使用。

## 阅读清单

当前格式为预览版 `version: 1`。默认输出缩进 JSON，`--json` 输出一行，错误写入 stderr。

| 字段 | 示例中的含义 |
| --- | --- |
| `host_functions.declared` | 4 个导入，包括没有调用点的 `unused` |
| `host_functions.referenced` | 3 个有调用点的导入，包括仅在 `debug_upload` 中使用的 `upload` |
| `host_functions.reachable` | 默认入口只需要 `image`、`translate` |
| `host_functions.dynamic` | 经闭包分发器可能到达的宿主函数，已计入 reachable |
| `calls` | 调用边、参数类型、常量及文件内 UTF-8 字节区间 `[start,end)` |
| `providers`、`actions` | 单独列出的 Provider 类型和动作权限需求 |
| `components`、`resources`、`translations` | `image`、`icons/search.svg`、`search.title` |
| `features`、`capabilities` | 默认入口建议启用 svg。选择 debug_upload 时需要 network |

分析按函数保留所有分支，遍历普通调用和 spawn，识别 defer、异步启动、select 和内建输出。接口调用覆盖降低后的全部候选分支。为保留类型表中的分发器索引，全部闭包分发器都作为额外根，可能多保留绑定。编译期消除的调用不会出现在清单中。直接生成的 `io::println` 等调用可以没有对应的源码导入声明。

## 给 Plico 和构建工具提供规则

[示例规则](../examples/inspect.json)由宿主维护，键为 VM 使用的精确导入名，如 `RustWidget.draw`。每个字段可选。组件、能力和 Cargo feature 由 `component`、`capability`、`feature` 指定。构建工具可以在运行 Cargo 前读取建议的 features。扫描本身不会改动 Cargo 配置或授予权限。

`resource` 和 `translation` 指定从零开始的参数序号，方法的接收者占第 0 位。只提取同一基本块中可证明的字符串常量，支持寄存器复制。未知参数的 `constant` 为 null。`dynamic_resources` 和 `dynamic_translations` 列出存在未知值的宿主函数，`unmapped` 列出无规则的可达导入。出现这些项时需要补充规则或保留对应资源集合。资源路径和翻译键来自脚本，打包器仍需限制读取目录和文件大小。

## 生成 Rust 绑定

```sh
tyle inspect examples/inspect.tyl --entry main --rules examples/inspect.json --bindings > bindings.rs
cargo test -p tyle-cli -p tyle -p tyle-compiler --test inspect
```

构建前用受信任的规则指定 Rust 导出函数路径 `rust` 和 fuel 成本 `cost`。生成器只把可达项写入 Rust 数组表达式。构建工具应检查退出码，成功后再替换生成文件。缺少映射或成本会报 E411。普通导出用 `#[tyle::export]`。自定义绑定可以提供相同的 `binding(cost) -> tyle::Binding` 工厂。Provider、动作和输出流等特殊权限仍需宿主显式配置。

宿主用相同的源码和入口裁剪函数，重新验证后链接。完整示例见 [Rust 集成测试](../crates/tyle/tests/inspect.rs)。

```rust
let ir = tyle_compiler::compile_ir(source)?;
let ir = tyle_compiler::inspect::prune(ir, &["main"])?;
let script = tyle::Host::new()
    .exports(include!("bindings.rs"))
    .link(tyle::vm::VerifiedModule::from_ir(ir))?;
let result = script.call::<i64>("main", (), 1000)?;
```

也可在 build.rs 中用 `analyze(&ir, &["main"])?.bindings(&rules)?` 生成同一份代码。裁剪会重排函数编号并移除失效的公开入口，请从新模块重新获取回调。VM 会检查全部保留的导入和签名。扫描只减少需注册的函数，最终二进制大小取决于 Rust 侧的依赖、条件编译和链接结果。

## 裁剪源码包

```sh
tyle bundle examples/inspect.tyl --tree-shake -o app.tylb
tyle inspect app.tylb --json --rules examples/inspect.json
tyle inspect app.tylb --rules examples/inspect.json --bindings > bindings.rs
```

示例中的 `debug_upload`、`upload` 和 `unused` 会从源码中删除，重新加载只需要 image 和 translate。传入 `--entry main --entry debug_upload` 则会保留 upload，生成 Rust 绑定时也必须给它提供规则。

源码裁剪会保留编译时需要的函数和类型定义，可能比 IR 裁剪多留代码。宿主要对重新编译得到的 IR 做精确的按入口链接时，可以继续调用 `inspect::prune`。
