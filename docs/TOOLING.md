# Tyle 开发工具

运行 `cargo build --locked -p tyle-cli`，将 target/debug 加入 PATH，或直接使用下列命令。

```sh
target/debug/tyle fmt --check examples/tests.tyl examples/schema.tyl
printf 'fn main()->i64{42}' | target/debug/tyle fmt -
target/debug/tyle test examples/schema.tyl
target/debug/tyle test --fuel 10000 examples/tests.tyl
target/debug/tyle lsp
```

## 查询 API 文档

```sh
tyle doc examples/sdk_config.tyl
tyle doc examples/sdk_config.tyl --name configure
tyle doc examples/sdk_config.tyl --name Target::triple --json
tyle inspect examples/sdk_config.tyl --docs --json
```

`doc` 默认输出 Markdown。单个源码文件只做词法和声明扫描，因此可以查看依赖尚未安装的 SDK。请用 `check` 验证程序。传入项目目录或源码包时先编译，再按已加载的源文件输出各自的声明。以上命令均不执行脚本入口。

`--name` 匹配区分大小写的短名或完整名称。短名可能匹配多个成员。找不到名称时报 E414。JSON 为文件数组，每个文件包含 `file`、`module` 和 `items`。每条声明包含种类 `kind`、名称 `name`、签名 `signature`、文档 `docs`、显式 `public` 标记，以及名称在文件内的 UTF-8 字节区间 `[start, end)`。结果包括私有声明。公开标记只描述源码中的 pub，不能据此判断链接权限。

Rust 工具可以直接调用编译器，无需创建 VM。

```rust
use tyle_compiler::docs;

fn print_api(src: &str) -> Result<(), tyle_compiler::Diagnostic> {
    for comment in docs::comments(src)? {
        println!("{:?} {:?}", comment.kind, comment.raw(src));
    }
    let api = docs::extract(src)?;
    for item in &api.items {
        println!("{}\n{}", item.signature, item.docs);
    }
    Ok(())
}
```

`docs::lex` 一次返回 token 区间与注释列表。嵌套块只记录最外层，插值表达式的注释带 `in_interpolation` 标记。`Documentation::at` 以声明名的起始字节查询条目。使用 `Project::sources()` 可遍历上次项目编译加载的文件及其全局偏移。

LSP 在悬浮和补全中以纯文本显示文档，文档符号列出具名成员。Rust 的 `#[tyle::export]` 函数、trait、公开 opaque 方法，以及 `#[derive(Tyle)]` 生成的结构体和枚举声明会保留字符串形式的 Rust 文档注释。导出 `Host::sdk()` 的文本后可直接用 `tyle doc` 查阅。

## fmt

`tyle fmt [--check] [PATH ...]` 接受文件和目录，默认当前目录。目录仅处理本层 .tyl 文件，不遍历依赖。默认使用四空格缩进、LF 换行，整理分隔符和运算符间距。保留行注释、块注释和字符串内容，插值内部保持原样。工具使用编译器的词法分析器，写入前再次检查 token 序列，在同一目录创建临时文件并替换原文件。不能分词、括号不配对、文件非普通文件时拒绝写入。按文件独立处理，跨文件不提供事务。格式化不检查类型，不保证消除所有可能的换行差异。

`--check` 只列出需修改的文件，存在差异或失败时退出 1。示例的重复格式化与编译检查见 [命令级回归测试](../crates/cli/tests/packages.rs)。

用 `tyle fmt -` 从标准输入读取单个 UTF-8 文档，将格式化结果写到标准输出。上限为 1 MiB，不能同时指定文件路径。`tyle fmt --check -` 只返回状态，已格式化时为 0，需要修改或输入无效时为 1。诊断写到标准错误。

## test

测试接受单个源文件、项目目录或源码包，默认当前项目。无需 main。项目只发现入口包中的测试。普通测试是标注 `#[test]` 的非泛型零参数函数，返回 bool。属性不会自动导出函数，普通运行也不会自动调用它。

```tyle
#[test]
#[case::positive(1, 2, 3)]
#[case::negative(a: -1, b: -2, expected: -3)]
#[case(0, 0)]
fn addition(a: i64, b: i64, expected: i64 = 0) -> bool {
    a + b == expected
}
```

每个 `#[case]` 生成一个零参数入口，参与模块的函数数上限。参数按普通调用规则静态检查，允许位置参数、命名参数、默认值和表达式。上例的 ID 依次是 `addition::positive`、`addition::negative`、`addition[2]`。未命名用例按函数上所有 case 的声明顺序从 0 编号。需要长期引用时建议使用唯一的具名标签。模块名也会成为 ID 的一部分。

```sh
tyle test --list --json examples/cases.tyl
tyle test --exact math::addition::negative examples/cases.tyl
tyle test --filter addition --json examples/cases.tyl
tyle test --ignored examples/cases.tyl
```

- `--list` 只编译并列举用例，不调用测试入口，不执行 case 的运行时实参。`tyle inspect --json` 也提供相同的 `tests` 清单。
- `--filter` 按 ID 的区分大小写子串匹配，`--exact` 按完整 ID 匹配，两者互斥。找不到精确 ID 报 E402。筛选不跳过编译和类型检查。
- `#[ignore]` 作用于整个测试函数，可放在 `#[test]` 前后。默认列出但跳过，配合 `--ignored` 只选择被忽略的用例。即使精确指定也需要 `--ignored` 才会执行。
- `--json` 在 stdout 输出单个对象，脚本输出和 profile 写入 stderr。清单含 `version` 和 `tests`。每项包含 `id`、`function`、`case`、`ignored`、文件、行列和 UTF-8 字节区间。显式 `arguments` 按源码顺序列出，JSON 标量直接给出，其他表达式用 `{"source":"..."}`，命名实参用 `{"name":"a","value":1}`。省略的默认参数不列入清单。
- 执行报告另含 `passed`、`failed`、`ignored` 计数和每项的 `status`。实际执行的用例含 `duration_ns`，失败项含 `error` 的错误码、消息与位置。编译错误仍走 stderr。
- 每个用例使用新 VM、独立堆和独立 `--fuel N` 预算，默认一百万。返回 true 通过，false 报 E403。Trap 不影响剩余用例。成功退出 0，执行时无匹配、编译错误或返回 false 退出 1，出现 Trap 退出 2，参数错误退出 3。

Rust 宿主可通过 `Project::test_cases()` 读取完整清单，使用 ID 对 VM 发起零参数调用。`Project::tests()` 和 `Module::compile_with_tests()` 只返回默认启用的入口。参见[参数化示例](../examples/cases.tyl)与[项目测试](../crates/cli/tests/packages.rs)。

## 原生 VM 性能统计

`tyle run --profile FILE_OR_PROJECT` 和 `tyle test --profile [PATH]` 在标准错误上输出每个入口的 JSON 统计，程序结果仍写到标准输出。Rust 宿主同样可用 `Vm::set_profiling(true)` 开始统计，并通过 `Vm::profile()` 读取快照。默认关闭。

堆扩容次数按各存储池实际增加容量的次数统计，字节数为新增容量，耗时为分配器调用的累计墙钟时间。同步入口耗时与 GC 单独统计。`--profile` 支持原生后端。

## lsp

编辑器以工作区根目录为当前目录启动 `tyle lsp`，通过标准输入输出交换带 Content-Length 的 JSON-RPC 消息。行列从零开始，列使用 UTF-16 单元。服务器支持全文替换和增量修改，同一批范围按给定顺序应用。过期版本或非法范围不会覆盖已打开的内容。打开和修改时发布首个编译错误，关闭时清除诊断。

- 支持全文格式化、顶层符号列表、同文件声明补全和跳转、跨包公开名称、预置 SDK、枚举变体及构造器方法的补全与导航。
- 悬浮在具名函数上显示签名。通过类型检查后，悬浮在普通形参或局部绑定上显示推导类型，跳转会定位到对应声明。不同泛型实例的类型不一致时省略该提示。未完成的代码仍可按词法块补全简单的 `let` 和 `const` 绑定。接收者为局部变量或形参时，按推导类型补全可见方法。悬浮显示签名和文档注释，方法也兼容原有的相邻行注释。跳转可定位源码中的方法，内存注入的 SDK 没有文件位置。未完成的 `w.` 可从显式标注、self 和简单构造调用恢复部分候选。尚不支持重命名。
- 工作区中的 `tyle.toml` 项目和宿主配置的 `projectPrelude` 会读取本地源码，已打开文档覆盖磁盘文件。服务器不执行脚本入口、不联网获取依赖。其他文档按单文件处理。收到 `workspace/didChangeWatchedFiles` 或 `textDocument/didSave` 时刷新打开项目的诊断。磁盘变更依赖客户端通知，服务器本身不监听文件系统。
- 最多同时打开 256 个文档，单文件上限 1 MiB，文档和 URI 合计上限 16 MiB，单条协议消息上限 8 MiB。见[独立进程协议测试](../crates/cli/tests/lsp.rs)。

### 增量分析

`tyle lsp` 为每个项目入口和独立文档保留一个增量编译会话及最近的分析结果。每份结果包含同一次编译生成的首个错误、源码位置及符号索引，诊断、补全、悬停和定义跳转共用它。

- 文档版本变化但文本相同可以复用结果。项目加载器只读取实际导入的包和入口文件的缓冲区文本，未读取的缓冲区仅修改内容不会触发该项目重新编译。文件集合变化可能触发重查。
- 最多缓存 8 个入口，添加第 9 个时清空会话。关闭文档或拒绝超限文档时也清空会话，避免保留已关闭的输入。关闭未保存的依赖后重新按磁盘内容检查仍打开的项目。
- 语法缓存以文件为单位，语义缓存以包为单位。改动一个文件会重查所属包，修改导出函数签名还会重查直接导入该包的其他包。独立文档修改后重新检查整份文档。

Rust 宿主如果只需要语法缓存，可以使用 `tyle_compiler::Project::with_syntax_cache()`。调用 `enable_index()` 后，还可通过 `local_at` 查询局部名称的定义字节区间和类型。

- 单文件 `compile_file` 从上次源码与当前源码共有的安全分隔位置继续分词，最多缓存前 16,384 个 token。切换目标位宽会清空缓存。`reused_tokens()` 返回复用量。
- 多文件项目缓存导入文件的语法，开启索引或增量会话时还缓存入口包内的文件。按路径和原始字节精确匹配，最多 128 个文件、4 MiB，每个候选文件最多 2,048 个 token。`syntax_cache_hits()` 返回命中文件数。
- 仅启用语法缓存时，修改源码后仍检查全部函数体。需要包级复用时，请参阅[增量编译](embedding.md#增量编译)和[编辑耗时测量](MEASUREMENTS.md#包级增量编译)。

### 宿主提供的类型声明

嵌入 Tyle 的工具可以在 LSP 初始化请求的 `params.initializationOptions` 中传入以下对象，让诊断识别宿主提供的类型和函数。

```json
{
  "preludes": {
    "BUILD.tyl": "struct Context { name: str }"
  }
}
```

键精确匹配文档 URI 的最后一个路径段，值是能独立通过检查的源码文本。服务器在单文件编译时前置这些声明，坐标、格式化和符号列表仍以原文档为准。初始化最多提供 64 组声明，合计不超过 1 MiB。声明与对应文档共享单文件限制。无效配置会返回 JSON-RPC 错误 `-32602`。更换声明后重新初始化服务器。
