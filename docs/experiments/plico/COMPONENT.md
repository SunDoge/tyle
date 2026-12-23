# Plico 的 #[component] 扩展与手写模板对照

本文记录列表专用实验。普通面板使用同一个属性注册机制，见[编辑器设置面板](SETTINGS.md)。

2026-12-19。目标是让脚本作者用已有的 Tyle 函数、循环、字符串插值和尾随闭包描述界面，复用[手写模板](TEMPLATE.md)的 Rust 执行路径。

## 提取过程

[示例](../../../experiments/plico/component.tyl)只写一次首行判断，函数名、行号、字符串片段、按钮标题和尺寸直接来自脚本。作者无需写 Op 数组、绑定函数名字符串或节点编号。

```tyle
#[component]
fn list(rows: i64, revision: i64) {
    column(2) {
        for item in 0..rows {
            row(4, 24) {
                let value = if item == 0 { counter(revision) } else { 0 };
                text("Item ${item}: ${value}");
                button("Open");
            };
        }
    };
}

pub fn counter(revision: i64) -> i64 {
    revision
}
```

[扩展](../../../experiments/plico/component.rs)向单文件编译器注册 component，在用户源码后追加私有 UI 函数定义以保留用户字节偏移。类型检查和验证完成后读取已检查的函数体，匹配列、范围循环、固定高度的行、单个条件绑定、插值标签和按钮。提取时不执行 list。宿主查验公开绑定的参数和返回类型，生成与 [template.tyl](../../../experiments/plico/template.tyl) 相同的有序 Op 数据，交给同一个 Template::from_ops。在窗口中，每帧只调用动态绑定。Plico 选择全量遍历、64 行一块的 memo 或虚拟列表。

这里的 UI 函数只用于描述模板，直接在 VM 调用 list 不会绘制界面。这个扩展只支持上述结构，静态部分必须是字面量，循环为 0..rows，条件按行号相等判断，其他行取零，绑定必须是公开 fn(i64) -> i64。无法识别的结构返回带位置的 PL001。当前没有点击事件、通用布局推导、动态重排或自动回退。诊断和更改样式、变量名、动态行、回调的测试均在构建探针时执行。

## 加载成本

同一 release 进程预热 10 对后交替编译 200 对，包含声明准备、编译、验证、提取或执行手写模板、绑定解析与工作区准备，计时结束后才释放产物。无需调用外部 C 编译器来加载模板。[加载样本](../../../experiments/plico/component-load.csv)以 ns 存储，下表单位 µs。

| 方式 | P50 | P95 | P99 |
|---|---:|---:|---:|
| 手写 | 21.85 | 24.46 | 26.06 |
| 自动提取 | 42.53 | 47.89 | 51.27 |

自动路径多约 20.7 µs。它还要检查循环和两个尾随闭包，两个输入的源码复杂度不同。单独启动进程时，自动分块和手写分块的首次加载分别为 0.260 和 0.245 ms。

## 1000 行真实窗口

沿用 [上次窗口环境](TEMPLATE.md) 和同一 Rust 探针。每种布局分开交替跑自动和手写两条路径，每条三轮。每轮 450 帧，只改首行。另开窗口先渲染简单组件 30 帧，第 31 帧挂载列表。[逐轮 CSV](../../../experiments/plico/component-window.csv)记录独立进程测量。表中为每列三轮中位数，单位 ms。首帧 show 已计入首帧重绘，加载和窗口初始化另计。

| 路径 | 首帧 show | 首帧重绘 | 已开窗挂载重绘 | 更新 show P50 | 更新重绘 P50 / P99 | 平均 FPS |
|---|---:|---:|---:|---:|---:|---:|
| 全量手写 | 1.027 | 80.68 | 90.05 | 0.485 | 3.133 / 5.507 | 134.53 |
| 全量自动 | 1.087 | 76.32 | 91.10 | 0.484 | 3.051 / 5.404 | 134.99 |
| 分块手写 | 0.981 | 85.36 | 69.15 | 0.048 | 1.311 / 2.743 | 136.15 |
| 分块自动 | 1.047 | 83.44 | 96.07 | 0.046 | 1.361 / 2.702 | 134.15 |
| 虚拟列表手写 | 0.084 | 23.30 | 5.09 | 0.033 | 0.368 / 0.701 | 129.63 |
| 虚拟列表自动 | 0.078 | 23.07 | 4.93 | 0.029 | 0.381 / 0.830 | 129.39 |

分块的已开窗挂载波动明显。手写三轮为 69.15、67.99、97.44 ms，自动为 96.11、96.00、96.07 ms。窗口记录中这一差异主要出现在 Plico 的 build 阶段。仅三轮，不能据此认定两种挂载等速或把差值归因于提取器。提取发生在开窗前。稳态中两条路径的重绘 P50 差距均在 4% 内。

按每轮第 61 到 400 帧统计，所有 6120 次重绘均在 8.33 ms 内。自动虚拟列表的呈现间隔 P99 为 9.07 ms。Weston 165 Hz 虚拟输出上的重绘数据不能保证物理屏幕逐帧稳定 120 FPS。三组分别有 3002、3018、123 个节点，仅组内比较自动和手写。

## 复现

先按[窗口配置](../../../experiments/plico/README.md#窗口复测)启动 Weston，刷新率 165000，repaint-window 为 5。从 Tyle 根目录运行。

```sh
export WAYLAND_DISPLAY=tyle-window-test
D=experiments/plico
probe=$(bash "$D/build.sh" templates /path/to/plico)
records=$(mktemp -d)
bash "$D/run_templates.sh" "$probe" "$records/runs" --component > "$records/summary.csv"
python3 "$D/template_stats.py" "$records/runs" --component
"$probe" compare-load 1000 > "$records/load.csv"
```

自动提取和手写模板的窗口模式均使用 VM。编译器可通过 [Rust API](../../ATTRIBUTES.md) 单独使用，普通 CLI 没有注册 Plico 扩展。
