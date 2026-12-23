# Tyle 文档

[项目首页](README.zh-CN.md) · [快速上手](README.zh-CN.md#快速上手) · [可运行示例](../examples/)

## 编写脚本

- [命令行指南](cli.md)介绍源码构建、示例输出、退出码和 Trap。
- [Tyle Core 1.0 与源码兼容性](stability.md)列出可长期依赖的语法、预览特性和实验接口。
- [语言导览](language-tour.md)用示例讲解类型推导、接口、闭包、迭代器和编译期计算。[语言约定](LANGUAGE.md)记录完整规则。
- [模块与依赖](MODULES.md)介绍多文件项目、`tyle.toml` 和 Git 子包。
- [开发工具](TOOLING.md)介绍格式化、脚本测试和编辑器支持。

- [C AOT 后端](aot.md)生成独立 C 程序或通过 tyle-build 嵌入 Rust 项目，支持 STC 容器、协作式任务和 Isolate 消息。

## 嵌入应用

- [静态扫描与按需绑定](inspect.md)介绍入口可达性、资源清单和 Rust 绑定生成。

- [嵌入指南](embedding.md)介绍 VM 调用、热重载、协作式任务、内存和授权。
- [Rust 绑定](BINDINGS.md) · [C 与 C++ 接口](../crates/ffi/README.md) · [浏览器与 Node.js](../web/README.md)
- [运行时边界](RUNTIME.md)说明资源预算、垃圾回收、宿主权限和隔离限制。

## 构建 GUI

- [Signal 库](SIGNALS.md) · [Plico 设置面板](../gui/README.md) · [样式与异步 HTTP](experiments/plico/UPDATES.md)
- [预编译行模板](experiments/plico/TEMPLATE.md) · [组件扩展对照](experiments/plico/COMPONENT.md) · [编辑器设置面板实现](experiments/plico/SETTINGS.md)
- [1000 行窗口测量](experiments/plico/PANEL_WINDOW.md)记录交互缓存、网络请求和呈现间隔的测试条件。
- [快照与常驻协程对照](experiments/plico/YIELD.md)比较健康页的更新、点击和长期内存占用。
- [页面状态与增量提交](experiments/plico/DIFF.md)比较 Rust 和 Tyle 持有状态时的全量声明与字段更新。
- [双向 yield 桌面示例](experiments/plico/EXCHANGE.md)用原生刷新按钮、类型化事件和按需取数驱动健康页。
- [声明式 Element 实验](experiments/plico/ELEMENT.md)比较返回组件树和逐控件声明，附桌面示例与测量。

## 开发与发布

- [测试与验收](testing.md) · [版本说明](RELEASE.md) · [变更记录](../CHANGELOG.md)
- [M1 基线](M1-BASELINE.md) · [性能测量与后端决策](MEASUREMENTS.md) · [VM 分发、对象访问与 GC 延迟](experiments/gc/vm-latency.md)
- [路线图](ROADMAP.md) · [属性设计草案](ATTRIBUTES.md) · [Schema 实验](SCHEMA.md)
