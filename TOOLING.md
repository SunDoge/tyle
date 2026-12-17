# Tyle 开发工具

运行 `cargo build --locked -p tyle-cli`，将 target/debug 加入 PATH，或直接使用下列命令。

```sh
target/debug/tyle fmt --check examples/tests.tyl examples/schema.tyl
target/debug/tyle test examples/schema.tyl
target/debug/tyle test --fuel 10000 examples/tests.tyl
target/debug/tyle lsp
```

## fmt

`tyle fmt [--check] [PATH ...]` 接受文件和目录，默认当前目录。目录仅处理本层 .tyl 文件，不遍历依赖。默认使用四空格缩进、LF 换行，整理分隔符和运算符间距。保留行注释和字符串内容，插值内部保持原样。工具使用编译器的词法分析器，写入前再次检查 token 序列，在同一目录创建临时文件并替换原文件。不能分词、括号不配对、文件非普通文件时拒绝写入。按文件独立处理，跨文件不提供事务。格式化不检查类型，不保证消除所有可能的换行差异。

`--check` 只列出需修改的文件，存在差异或失败时退出 1。示例的重复格式化与编译检查见 [命令级回归测试](crates/cli/)tests/packages.rs)。

## test

`tyle test [--fuel N] [PATH]` 接受单个文件或带 tyle.toml 的项目目录，默认当前项目。无需 main。用 `#[test]` 标记无参数、返回 bool 的非泛型具名函数，错误签名报告 E256。测试函数照常参与编译，属性不会自动导出它，普通运行也不会自动调用它。

项目测试只执行入口包的测试。每个测试使用新的 VM、独立堆和独立 fuel 预算，默认一百万，无宿主导入权限。返回 true 通过，false 报 E403。单个测试发生 Trap 不影响后续测试。全部通过退出 0，无测试、编译错误或返回 false 退出 1，出现 Trap 退出 2，参数错误退出 3。见[项目测试](crates/cli/)tests/packages.rs)。

## lsp

编辑器应以 `tyle lsp` 启动进程，使用标准输入输出及 Content-Length 封装 JSON-RPC 消息，关联 .tyl 文件。支持 initialize、全文同步、打开和修改时发布首个编译错误、关闭时清除诊断、全文格式化、顶层符号列表与 shutdown / exit。坐标从零开始，列使用 UTF-16 单元。忽略过期版本，支持最多 256 个打开的文档，单文件上限 1 MiB，总缓存约 16 MiB，单条协议消息上限 8 MiB。

当前按单文件检查内存文本。服务器不读取 URI 所指的磁盘内容，不加载相邻包、不执行入口或获取 Git 依赖。涉及多文件引用时以 `tyle check 项目目录` 的结果为准。当前不提供补全、跳转和重命名。见[独立进程协议测试](crates/cli/)tests/lsp.rs)。
