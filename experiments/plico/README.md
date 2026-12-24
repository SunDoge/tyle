# Plico 列表与构造函数内联 · 2026-12-18

[Immediate P0 窗口实测](../../docs/experiments/plico/IMMEDIATE.md)对照 1000 行下的纯 Rust、Signal、手写模板和编译器提取的动态槽位，分开测量全量声明和分块缓存。

[1000 行响应式组件窗口复测](../../docs/experiments/plico/PANEL_WINDOW.md)比较通用 Panel、增量 GC 与纯 Rust 的重绘和实际呈现间隔。另有[交互缓存与异步请求](../../docs/experiments/plico/PANEL_WINDOW.md#交互缓存与异步请求)的 1000 行组合测试，包含 Plico 事件修复补丁和复现命令。

[可运行的编辑器设置面板](../../docs/experiments/plico/SETTINGS.md)展示了嵌套组件、状态绑定、事件回调和 JSON 保存。
[异步更新面板](../../docs/experiments/plico/UPDATES.md)展示脚本样式、同步 Rust 函数、异步 HTTP 请求和取消操作。


同一份 [列表脚本和宿主](list.rs)，仅首行文字变化，每次重新生成整份声明。每个 tick 仍给 40,000 条指令。未引入 Signal，未手动提取静态样式。测试使用 Plico 工作区快照（基于 51b78664）及其 Tyle 分支（基于 6b532a2，含本地改动）。在临时副本中只替换本次改动的编译器和验证器文件。两个版本都用相同的 Plico 扩展接口和依赖，单独检出这两个提交无法精确还原本地扩展。

Linux x86_64，Intel Core Ultra 9 285K，CPU 4，rustc 1.100.1，Cargo release。5 轮交替顺序运行，表中耗时为各轮 p50 的中位数，单位 ms。[逐轮数据](list.csv) 包含 p95 和最大值。

| 行数 | dispatch 前 → 后 | 完成一次脚本帧的耗时前 → 后 | 60 个虚拟 tick 的提交数前 → 后 | 含树更新的单 tick 耗时前 → 后 |
| ---: | ---: | ---: | ---: | ---: |
| 100 | 0.3573 → 0.3258 | 0.3581 → 0.3246 | 60 → 60 | 0.4616 → 0.4268 |
| 500 | 1.7563 → 1.5977 | 1.7683 → 1.5840 | 30 → 60 | 1.4117 → 2.0096 |
| 1000 | 3.5154 → 3.1845 | 3.5375 → 3.1696 | 20 → 30 | 1.6568 → 2.2225 |

dispatch 和 raf_cpu 各预热 11 次，采样 70 次。raf_cpu 累加一次提交涉及的 advance_to 调用墙钟耗时，排除 tick 间等待。TreeTester 用 800×600 视口，预热 12 个 tick，随后推进 60 次，每次虚拟时间增加 8333 µs，检查首行文字与提交序号。500 和 1000 行时每次提交需要的 tick 分别从 2、3 降到 1、2。每个 tick 可以推进更多脚本和树更新，单 tick 耗时随之增加。未测窗口、GPU 或实际显示帧率。

## 第二轮 · 数组融合与循环不变量外提

[第二轮数据](arrays.csv) 的 before 为第一轮内联版本，after 为本轮版本。两边均重新构建并加入 tree_commit 计时。沿用上面的 5 轮交替采样方法，表中单位为 ms。两轮实验各自有配对基线。

| 行数 | dispatch 前 → 后 | 含树更新的一次完整提交前 → 后 | 单 tick 前 → 后 |
| ---: | ---: | ---: | ---: |
| 100 | 0.3215 → 0.3001 | 0.4210 → 0.4003 | 0.4210 → 0.4003 |
| 500 | 1.5785 → 1.4678 | 1.9799 → 1.8825 | 1.9799 → 1.8825 |
| 1000 | 3.1335 → 2.9542 | 4.3812 → 4.1914 | 2.1890 → 2.4305 |

tree_commit 累加两次提交之间每次 TreeTester.advance 的耗时，排除虚拟 tick 间等待。1000 行仍需两次推进，每 60 个 tick 提交 30 次。完整提交耗时下降 4.3%，单 tick 的 p50 和 p95 分别升至 2.4305 和 2.5134 ms。两段工作量分布变得更不均匀。100 和 500 行仍为每 tick 一次提交。

编译器将仅由常量组成且只写一次的值提前到循环入口，每个函数最多提前 32 槽。零次循环也可能执行这些常量指令。分配、调用和可能触发算术错误的运算都留在原路径。对同一基本块内只有一次使用的中间数组，最多将 16 个元素的连续追加合成一次构造。遇到分支、调用、其他分配或可能触发陷阱的运算即停止合并。中间数组有其他读取时保留快照。减少分配会改变资源耗尽的时机。

## 复测

准备两份支持 ScriptView 和 FrameScript 的相同 Plico 工作区副本，分别在嵌套的 repos/tyle 保留原版和应用本次编译器及验证器修改。也可以在独立 Cargo 工程中复制 plico-tyle 的 src，使用相同的 plico-tree、tyle 路径依赖和 snafu 0.9.2，像本次测量一样隔离外层工作区的构建配置。对照数据写入 comparison.csv。以下命令在本目录执行，两个环境变量分别指向两份 plico-tyle 包目录。

```sh
for pkg in "$BEFORE" "$AFTER"; do
    mkdir -p "$pkg/examples"
    cp list.rs "$pkg/examples/list.rs"
    cargo build --release --manifest-path "$pkg/Cargo.toml" --example list --target-dir "$pkg/target"
done
python3 compare.py 4 "$BEFORE/target/release/examples/list" "$AFTER/target/release/examples/list"
```

Tyle 独立回归测试可在仓库根目录执行 `cargo test -p tyle-compiler --test constructors`。内联限于循环中的短直线构造函数，最多 4 层、每处 32 条展开预算。仅在基本块内转发单次写入的值。保留所有数组分配和追加、未能证明标签匹配的字段读取以及宿主调用。优化会改变指令数、fuel 用量和栈空间需求。重写结果须重新通过验证，超限则保留原模块。

## 原生窗口与呈现反馈 · 2026-12-18

[窗口探针](window.rs) 使用 Plico desktop 的 run_tree 注入系统时钟。直接使用 TreeSource::new 没有时钟，无法持续驱动动画。沿用第二轮编译器和 1000 行列表，每次重新声明全部行，首行数字递增。窗口大小 800×600 逻辑像素，2 倍缩放，视口仅显示一部分行。窗口记录为 3002 个节点。Plico wgpu 使用 Intel Graphics ARL、Mesa 25.0.7、Vulkan、Mailbox。物理输出为 3840×2160、59.997 Hz，锁屏时首帧提交后没有连续回调。以下使用独立 Weston 14.0.2 合成器上的原生 Wayland 窗口，包含 GPU 绘制和合成器反馈，无法验证物理扫描输出。

每次运行 450 次 show，取第 61 至 400 次。用 PLICO_FRAME_FILE 记录的 wp_presentation 时间戳计算呈现间隔和平均 FPS，同时核对脚本提交计数、presented 和反馈帧号。默认每次恢复 40,000 条指令，340 次回调呈现 170 次。临时副本中提高至 120,000 后呈现 340 次。未改应用默认配置。[逐轮数据](window.csv) 中 live 表示 120 Hz 虚拟输出，fast 表示 165 Hz，文件名前缀 40 和 120 表示千条指令，1 表示单行对照。下表取三轮各指标的中位数。

| 虚拟输出 | 指令预算 | 呈现 FPS | 帧间隔 p50 / p95 / p99 (ms) | 每次提交累计 redraw p50 / p99 (ms) |
| --- | ---: | ---: | ---: | ---: |
| 120 Hz | 40k | 52.57 | 19.003 / 19.478 / 20.356 | 9.291 / 10.747 |
| 120 Hz | 120k | 103.54 | 9.959 / 11.037 / 11.334 | 7.985 / 10.192 |
| 165 Hz | 40k | 67.46 | 14.706 / 15.570 / 16.781 | 8.507 / 11.203 |
| 165 Hz | 120k | 136.36 | 8.155 / 8.747 / 9.011 | 6.016 / 7.370 |

redraw 累加相邻脚本提交间的宿主重绘墙钟时间，包含提交等待，不能当作 GPU 执行时间。单行对照在标称 120 Hz 下为 100.27 FPS，合成器节奏也影响结果。165 Hz 下放宽预算后三轮分别为 136.36、136.58、116.63 FPS，1017 个呈现间隔中有 516 个超过 8.33 ms。短测未证实稳定 120 FPS。

### 窗口复测

在上面的独立副本添加 plico-desktop 路径依赖并启用 profiling，添加 tracing-subscriber 0.3，启用 plico-tyle 的 desktop feature。将 window.rs 复制到 examples。使用未改动的 40k 配置构建一次，仅在对照副本的 src/frame.rs 中把 FRAME_INSTRUCTIONS 改为 120_000 后再构建。单行对照把探针脚本中的 rows=1000 改为 rows=1。用完整安装的 Weston 启动独立会话，配置文件的 core.repaint-window 在 120 Hz 下为 7，165 Hz 下为 5，shell.panel-position 为 none。两种配置分别使用 120000 和 165000 mHz。先在一个终端运行合成器，再在另一个终端运行探针。每轮使用新的输出文件名。

```sh
weston --backend=headless --renderer=gl --width=960 --height=720 --scale=2 \
  --refresh-rate=120000 --socket=tyle-window-test --config="$PWD/win.ini"
```

```sh
cargo build --release --features desktop --example window
WAYLAND_DISPLAY=tyle-window-test PLICO_FRAME_FILE="$PWD/40-live1.jsonl" \
  timeout 22 ./target/release/examples/window >40-live1.csv
python3 /path/to/tyle/experiments/plico/window_stats.py 40-live1.csv
```

## Signal 原型 · 2026-12-18

[SignalView](signal_view.rs) 在相同 Plico 副本中使用 [Tyle Signal](../../docs/SIGNALS.md)。脚本挂载一次 1000 行，每行各有一个 Signal 和一个 effect。启动时检查 1000 次文本写入，此后每次更新只接受第一行的一次正确写入。每次 show 都执行真实的 Content::show，仍遍历整棵树，窗口记录仍为 3002 个节点。文本定位使用静态列表的声明顺序索引，暂不覆盖插入、删除、重排和点击交互。挂载成本不在稳态数据内。

[配对测量](signals.csv) 中前缀 120 表示原 FrameScript 每次恢复 120k 指令，signal 表示宿主每次 show 同步调用一次 change，分别使用 5000 万挂载 fuel 和 100 万更新 fuel。两边每次 show 都提交一帧。这里比较两种完整更新路径，指令切片与 fuel 的单位不同。final1 至 final3 使用 165 Hz 虚拟输出，第 2 轮交换启动顺序。下表取三轮中位数。

| 路径 | 重绘 p50 | 重绘 p99 | 呈现 FPS | 呈现间隔 p99 | 呈现间隔 > 8.33 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| 每帧重建声明 | 5.856 ms | 9.477 ms | 130.09 | 10.649 ms | 573 / 1017 |
| Signal 更新文本 | 3.006 ms | 5.398 ms | 133.81 | 8.856 ms | 171 / 1017 |

重绘 p50 下降 48.7%。另一次 120 Hz 虚拟输出对照（final120）中，重绘 p50 从 7.659 降至 3.807 ms，呈现速率从 105.78 变为 100.62 FPS。实际帧间隔还受合成器调度影响，未验证物理屏幕稳定 120 FPS。

### 复测 SignalView

只在独立的基准副本中操作。让 Plico 使用包含 Ref 支持的 Tyle 工作区，在 plico-tyle 的 tyle 依赖上启用 signals。沿用上节的窗口探针、profiling 和 Weston 设置。

1. 复制 signal_view.rs 到 src，在 src/content.rs 末尾加入 `include!("signal_view.rs");`，在 src/lib.rs 导出 `pub use content::SignalView;`。当前版本将 compile_module 最后的 `Module::compile(source)` 换成 `tyle::signals::compile(&source)`。本节历史数据使用已删除的 Rust 图，新版结果见下节。
2. 基准副本的 Bindings::new 在声明导入后还缺少 Signal 和 replace_label 的授权。将该方法中提前执行的 runtime.link 延后到注册完成，由 ReactiveVm::new 统一检查全部导入。
3. 复制 window.rs 为 examples/sig.rs，把 FrameScript 换成 SignalView。删除 BODY 和 source 拼接，改用 `let view = SignalView::mount()?;`，移除针对 FrameScript::error 的断言。SignalView 内部会校验每次提交。
4. 运行 `cargo build --release --features desktop --example sig`。按上节方式设置 PLICO_FRAME_FILE 并运行 sig，使用 window_stats.py 处理同名 CSV 和 JSONL。

## Ref 版 Signal 窗口复测 · 2026-12-18

沿用上述独立 Plico 快照和桌面探针，保留 Plico 分支的尾随方法闭包与批量导入扩展。同步当前编译器和 VM 的 Ref 改动，替换整个 signals 目录，仅调用 `tyle::signals::compile`。Intel Graphics ARL、Vulkan、Mailbox、Weston GL。物理输出为 59.997 Hz，以下时间戳来自独立 Wayland 合成器。每帧只改变首行，核对全部提交编号、文本写入、3002 个节点及呈现反馈。

原更新预算 100 万 fuel 在第 178 次更新触发 OutOfFuel。将探针每次更新上限改为 1000 万，保持挂载 5000 万、自动增量 GC 和节点上限 2048。下节记录定位结果。复现本组原始数据时，移除探针中的 compaction_pending 分支并将 change 上限改回 1000 万。该上限不代表实际消耗，也不保证更长时间运行一定足够。

[逐轮数据](cell-window.csv)。短测各三轮，表中取每列中位数，超预算次数合并统计。复测长帧序列时将窗口探针中的两处 450 改为 4050，仍跳过前 60 帧和最后 50 帧，用相同的 window_stats.py 统计。

| 虚拟刷新率 | 呈现 FPS | 呈现间隔 p50 / p95 / p99 (ms) | 重绘 p50 / p99 (ms) | 呈现间隔超过 8.33 ms |
| --- | ---: | ---: | ---: | ---: |
| 120 Hz | 100.80 | 9.986 / 11.288 / 11.480 | 3.916 / 6.337 | 929 / 1017 |
| 165 Hz | 135.77 | 7.785 / 8.791 / 9.104 | 3.250 / 5.406 | 302 / 1017 |
| 165 Hz 长测 | 133.40 | 7.815 / 8.774 / 9.098 | 3.267 / 5.699 | 829 / 3939 |

[长测逐帧记录](cell-frames.csv)覆盖 29.528 秒，3940 次提交均有呈现反馈。每个连续 120 个间隔的速率按 120 × 10⁹ / (displayed_ns[i+120] − displayed_ns[i]) 计算，最低 126.99 FPS。最长间隔 9.394 ms。show 包含脚本更新和树遍历，p50 / p99 为 0.633 / 0.864 ms。只有 1 次重绘超过预算，但 21.0% 的呈现间隔超过预算。165 Hz 下能维持每秒 120 帧以上的吞吐，仍未做到逐帧稳定在 8.33 ms 内。不能仅凭这些指标把波动归因于某一渲染阶段。

### 第 178 次更新的 OutOfFuel

在原 100 万更新预算下记录 VM 收集前的统计。第 400 次增量扫描后，空洞为 333168 字节，超过当时有效载荷 665568 字节的一半。下一次自动回收因此走全量路径。第 178 次更新到达该安全点时只消耗了 587 fuel，剩余 999413。全量预扣包括 12977 个对象槽的扫描与压缩成本（每槽 32）、998736 字节载荷、2002 个宿主根及其余根等，共 1416112 fuel，扣费失败。预扣是工作量上界，不能直接换算为时间。

当前 [SignalView](signal_view.rs) 在每次进入脚本前检查 Heap::compaction_pending()。第一个 Signal 已 persist，其他节点由注册表持有，因此可传空的额外根列表。只有出现待压缩碎片或扫描要求完整追踪时才显式 collect。这个操作由宿主单独承担，计入 show 与重绘耗时。自动 GC 保持开启，脚本内部的 GC 计费规则不变。如果单次调用内分配过多或对象槽不足，仍可能触发全量回收和 OutOfFuel。接入时需要预算宿主维护时间，并传入所有未持久化的活跃根。

[165 Hz 复测](cell-maintenance.csv)沿用 4050 帧探针和 5000 万挂载预算，恢复 100 万更新预算。临时副本额外记录维护发生的 revision。只在 revision 173 前维护一次，该帧 show 1.136 ms、重绘 3.323 ms。3940 次稳态提交均有反馈，平均 132.90 FPS，最慢连续 120 个间隔为 127.16 FPS。重绘 p99 为 5.578 ms，3939 次重绘均在 8.33 ms 内。呈现间隔 p99 为 9.116 ms，845 个间隔超预算。这次修改解决了已复现的脚本预算耗尽，呈现节奏仍有波动。

### P0 窗口长测

在上节窗口探针副本同步 P0 的 VM、编译器和 Tyle Signal，仍为 165 Hz Weston GL、4050 帧、1000 行仅首行变化。保留自动增量 GC、宿主维护检查和每次更新 100 万 fuel。Plico 桌面依赖使用本次本地工作区（基于 d37cd888，含未提交变化），因此这里检验能否持续工作，不用跨版本 FPS 差值估算 VM 加速比。

[逐轮数据](p0-window.csv)覆盖 29.72 秒，3940 个稳态帧均有呈现反馈。平均 132.53 FPS，最慢连续 120 个间隔为 127.42 FPS。show p50 / p99 为 0.591 / 0.806 ms，重绘 p50 / p99 为 3.351 / 5.873 ms。仅在第 297 次更新前执行主动维护，该帧重绘 4.595 ms。3939 个间隔中，重绘超预算 0 次，实际呈现超过 8.33 ms 共 858 次，呈现间隔 p99 为 9.070 ms。未验证物理高刷新率屏幕。

### 挂载和增量回收优化后

[复测记录](scale-window.csv)沿用 165 Hz Weston GL 虚拟输出与 4050 帧探针，依然只改 1000 行中的首行。Plico 桌面依赖为本地工作区（基于 554ddc24，含本地改动），本次窗口测量只验证持续运行，不能把跨版本差值归因于 Tyle。挂载及回收前后的同版本基准见[独立对照](../signals/README.md#挂载增量回收与大集合)。

稳态区间 29.35 秒，共 3940 次呈现，平均 134.19 FPS，连续 120 个间隔最低 126.98 FPS。show p50 / p99 为 0.584 / 0.758 ms，重绘 p50 / p99 为 3.226 / 5.258 ms。第 309 次更新前执行一次主动维护，该帧重绘 4.503 ms。3939 次重绘均在 8.33 ms 内，实际呈现间隔有 970 次超过预算，p99 为 9.063 ms。未测物理高刷屏。

## UI 模板编译

[模板、Signal 和 Rust 的窗口对照](../../docs/experiments/plico/TEMPLATE.md)分别测量加载、首次挂载、已开窗挂载和首行更新，并对齐分块缓存与虚拟列表。

[自动提取与手写模板对照](../../docs/experiments/plico/COMPONENT.md)使用宿主注册的 `#[component]` 扩展，测量加载、挂载和三种布局的更新帧时间。
