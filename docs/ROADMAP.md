# Tyle 嵌入式开发路线及验收记录

当前优先完善寄存器 VM 的 Rust 绑定与 Plico 嵌入体验。

每项以可运行示例、回归测试和实测记录验收。未验收项保持开放。

| 阶段 | 工作 | 证据 |
| --- | --- | --- |
| P0 | str、Vec、Map、迭代器、math、fmt、JSON、Option、Result、bytes 标准库 | [语义测试](../crates/compiler/)tests/stdlib.rs)、[示例](../examples/standard.tyl)，collect 仍逐项复制 |
| P0 | 字符串插值、静态格式检查、输出计费 | [插值测试](../crates/compiler/)tests/stdlib.rs)、[后端对照](../crates/wasm/)tests/differential.rs) |
| P0 | 持久引用、弱引用、运行中回收、挂起任务根、宿主资源析构 | [长调用与弱引用](../crates/compiler/)tests/roots.rs)、[GUI 回调](../crates/tyle/)tests/bindings.rs)，寄存器 VM 可选保守扫描 |
| P0 | 多文件、宿主加载器、跨包可见性、tyle.toml、Git 子包与锁文件 | [项目](../crates/compiler/)tests/project.rs)、[本地 Git 集成](../crates/cli/)tests/packages.rs)、[模块文档](MODULES.md)，远程传输待实测 |
| P0 | 有界调用栈、文件位置和诊断 | [栈截断与复用](../crates/compiler/)tests/trace.rs)、[CLI 行列](../crates/cli/)tests/examples.rs)，[多文件位置](../crates/cli/)tests/packages.rs) |
| P1 | if 表达式、元组和多返回、解构、let else | [示例](../examples/branches.tyl)、[分支](../crates/compiler/)tests/if_expr.rs)、[解构](../crates/compiler/)tests/destructure.rs) |
| P1 | defer 及取消、Trap 清理 | [同步导入与块退出](LANGUAGE.md#defer-资源清理)、[取消、GC 和故障](../crates/compiler/)tests/defer.rs)、[后端对照](../crates/wasm/)tests/differential.rs) |
| P1 | 泛型接口与自定义迭代协议 | [Counter](../examples/iterator.tyl)、[类型约束、状态与惰性](../crates/compiler/)tests/user_iterator.rs)、[后端对照](../crates/wasm/)tests/differential.rs) |
| P1 | C API 和 C++ 宿主 | [ABI 与限制](../crates/ffi/)README.md)、[C11](../crates/ffi/)tests/host.c)、[C++17](../crates/ffi/)tests/host.cpp)、[动态链接测试](../scripts/test-ffi.sh) |
| P1 | fmt、test、LSP | [命令与边界](TOOLING.md)、[项目测试](../crates/cli/)tests/packages.rs)、[编辑器协议](../crates/cli/)tests/lsp.rs)，LSP 按单文件检查 |
| P2 | 增量 GC、性能统计、断点、单步和局部变量 | 待验收 |
| 实战 | 数千行 Plico GUI 插件，验证真实交互、回调注销、错误恢复、热重载和数小时运行的资源变化 | [Plico 原型](../gui/README.md) 已验证点击、回调、故障恢复和重载，规模与长时间运行待验收 |

工作区通用检查使用 README 中的验收命令，并覆盖全功能 debug、release、Clippy、属性与模糊测试。VM 保持无默认 I/O 权限，线程、执行器与能力授权归宿主。
