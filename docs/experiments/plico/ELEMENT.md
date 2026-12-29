# Plico 的 Tyle 声明式前端实验

2026-12-23。在同一健康页面上对照[原先的双向 yield 驱动](EXCHANGE.md)。两条路径使用相同的 Plico 保留树、原生刷新按钮、分类事件和按需计数读取。Rust 的 Immediate API 和 Tyle 语言均未改动。

## 运行

在 Tyle 仓库根目录执行。需要本地 Plico 工作区，测试使用基于 `d9f3ab55`、含类型化事件等本地改动的版本。构建脚本复制 plico-tyle 到临时目录以使用内部接口。

```sh
P=/home/me/code/projects/plico
experiments/plico/diff/window.sh "$P"
TYLE_GUI_CHECK=1 experiments/plico/diff/window.sh "$P"
TYLE_GUI_EXCHANGE=1 experiments/plico/diff/window.sh "$P"
CPU=2 experiments/plico/diff/run.sh "$P" /tmp/tyle-element
```

第一条打开新版窗口，第二条做自动断言，第三条打开旧版。最后一条复测全部路径，省略 CPU 可取消绑核。

![Xvfb 窗口中选择 Category 2 后点击 Refresh，第一行变为 1，选择保持为 2](../../../experiments/plico/diff/element/health.png)

## 页面作者写什么

[脚本](../../../experiments/plico/diff/element.tyl)用 `init` 定义局部状态，`view` 返回可组合的值，`update` 处理类型化事件并返回新状态。只有首次挂载构造完整树。刷新只读取一个 Rust 计数，选择变化时只更新摘要。

```tyle
pub fn view(rows: i64, selected: i64) -> Element {
    let categories = (0..rows).map(|i| category(i)).collect();
    .Column(4.0, Vec::<Element>(
        heading("Vault health"),
        refresh_button(.{label: "Refresh"}, .Refresh),
        .Group(categories),
        .Text("summary", "Selected ${selected}")
    ))
}
```

`Group` 在挂载时展开为同级子节点，不生成布局包装。试验中循环反复赋值 `children = children.push(...)` 在 1000 行时耗尽 100 万 fuel，改用迭代器收集后沿用原预算。脚本有效行数从 36 行降至 32 行，旧版按拼接后的页面与事件循环计算，去掉模板占位行、空行和整行注释。主要收益是消除了脚本里的协程调度和节点索引约定。

[Rust 注册](../../../experiments/plico/diff/probe.rs)使用已有的原生按钮：

```rust
#[derive(Tyle)]
struct RefreshButton {
    label: String,
}

let mut surface = Surface::<Action>::new()
    .button("refresh_button", |ui, props: &RefreshButton| {
        button(&props.label).show(ui).clicked()
    })?;
let module = surface.panel::<i64>(source)?;
```

[Surface](../../../experiments/plico/diff/surface.rs) 根据注册项生成封闭的 Element 枚举、类型化构造函数和 session 循环。根元素通过一次 yield 交付。Rust 按已验证的字段布局遍历子向量，在当前暂停期间生成 Content 和名字到节点的映射。只有 Rust 持有 Ui。原生组件保留解码后的属性和宿主生成的事件令牌。更新按名称寻址，整批验证成功后再修改标题。

自动检查覆盖嵌套行列、原生属性类型、错误事件、重复绑定、未知名称、重复写入、批次回滚和刷新后保留选择。另在独立 Xvfb 窗口点击并检查截图。Xvfb 报告无 DRI3，未测硬件呈现。

## 实测

Linux x86_64，Rust 1.100.1，release，逻辑 CPU 2。3 个计时进程轮换 7 条路径，预热后每进程 10 轮。各行给出三个进程 P50 的中位数，单位 ms。首挂包含 VM 初始化、组件声明和首次 TreeTester 帧，排除编译。准备阶段只计驱动中生成与交付声明的时间，已计入首挂。各规模分别为 400、200、100 次更新样本。计时不含桌面窗口呈现。

| 行数 | 路径 | 首挂 | 首挂准备 | 单行更新 | 刷新点击 | 分类切换 |
|---:|---|---:|---:|---:|---:|---:|
| 5 | Exchange | 1.274 | 0.035 | 0.0143 | 0.0169 | 0.0096 |
| 5 | Element | 1.254 | 0.021 | 0.0144 | 0.0170 | 0.0096 |
| 100 | Exchange | 2.743 | 0.230 | 0.0457 | 0.0672 | 0.0715 |
| 100 | Element | 2.414 | 0.131 | 0.0459 | 0.0676 | 0.0718 |
| 1000 | Exchange | 14.451 | 1.979 | 0.354 | 0.551 | 0.672 |
| 1000 | Element | 13.513 | 1.189 | 0.352 | 0.550 | 0.674 |

1000 行首挂准备时间减少约 40%，总首挂减少约 6.5%，仍超过 120 Hz 的 8.33 ms 单帧预算。刷新点击 P95 从 0.691 ms 到 0.688 ms。按名称更新的准备时间从 1.749 µs 增至 2.096 µs。首次挂载时累计分配从 21,900,328 增到 22,537,746 字节，增加约 2.9%。分配测试单独运行，统计整帧累计申请量，不能当作常驻内存。两条路径单行刷新、选择和重复选择分别交付 13、10、0 字节动态标题，不包括绑定名、事件或内部复制。

[计时](../../../experiments/plico/diff/element/time.csv) · [分配](../../../experiments/plico/diff/element/alloc.csv) · [标题](../../../experiments/plico/diff/element/transfer.csv)

## 边界

当前只支持行、列、分组、文本、按钮和可点击原生叶子。标题绑定名全页唯一，局部更新需要显式 patch。没有自动依赖追踪、列表虚拟化、结构增删或热重载状态迁移。组件数和嵌套受限，坏批次不会部分修改标题，但脚本状态和已经执行的 Rust 动作不会回滚。测试驱动仍按健康页协议手动编码事件和计数请求，使用断言处理异常。此实验尚未提供稳定的公共面板 API 或不可信插件隔离。
