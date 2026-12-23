# Plico 健康页的双向 yield

在 Tyle 工作区根目录运行以下命令打开 5 行桌面示例。选择分类，再点 Refresh。原生 Rust 按钮会刷新第一行的计数，当前选择保留。数据是合成的，示例不读取密码库。

```sh
TYLE_GUI_EXCHANGE=1 experiments/plico/diff/window.sh /home/me/code/projects/plico
```

需要包含类型化事件支持的 Plico 工作区。本次使用本机基于 `d9f3ab55` 的版本及其本地改动。[构建脚本](../../../experiments/plico/probe-build.sh) 复制 plico-tyle 到临时目录，复用内部声明和提交接口。实验不改外部仓库，也没有发布新的 Plico API。

## 一次交互

1. [页面](../../../experiments/plico/diff/health.tyl)首次挂载时注册 Rust 按钮和 Tyle 分类按钮。脚本在 `let action: Action = yield;` 等待。窗口空闲时无需反复调用脚本。
2. Plico 将按钮令牌解析为 Rust 的 `Action`。宿主检查枚举布局，把该事件写回[常驻协程](../../../experiments/plico/diff/exchange.tyl)。分类选择保存在脚本局部变量里。
3. 刷新时 Rust 更新第一行计数。Tyle 在嵌套函数中执行 `let count: i64 = yield 0;`。宿主检查索引并回复一个整数。中途不提交 UI 批次，也不重置 fuel。
4. 到达下一个事件等待点后，宿主验证整批标题再写入保留树。刷新和切换各提交一条，重复选择提交零条。关闭窗口时释放任务和工作区。

[驱动代码](../../../experiments/plico/diff/probe.rs)使用固定页面布局和可信测试脚本。枚举参数按已检查的布局手动编码，控件位置由固定模板决定。断言失败会中止示例。生产环境还需要错误恢复、动态绑定和更严格的授权。手动回复只控制执行顺序，不能延长 Rust 借用的有效期。

## 复现与测量

```sh
TYLE_GUI_EXCHANGE=1 TYLE_GUI_CHECK=1 experiments/plico/diff/window.sh /home/me/code/projects/plico
CPU=2 experiments/plico/diff/run.sh /home/me/code/projects/plico /tmp/tyle-ui
```

第一条用 TreeTester 驱动桌面示例。第二条对 5、100、1000 行轮换测试六条路径。沿用[增量提交实验](DIFF.md)的采样方式，所有路径都换成相同的原生刷新按钮。以下为 1000 行时三个 release 进程统计量的中位数。除最后一列外单位为 ms。计时包含 TreeTester 的输入与树更新，不含窗口呈现和 GPU。

| 路径 | 首挂 P50 | 单行更新 P50 | 刷新点击 P50 | 分类切换 P50 | 重复选择 P50 | 刷新点击 P95 | 刷新准备 P50 µs |
|---|---:|---:|---:|---:|---:|---:|---:|
| TyleFull | 14.381 | 2.322 | 2.511 | 2.632 | 2.303 | 2.647 | 1917.850 |
| RustDiff | 14.237 | 0.354 | 0.561 | 0.681 | 0.367 | 0.701 | 1.878 |
| TyleDiff | 14.738 | 0.355 | 0.561 | 0.680 | 0.368 | 0.701 | 1.762 |
| Exchange | 14.329 | 0.356 | 0.561 | 0.680 | 0.368 | 0.700 | 1.744 |

Exchange 与单向 TyleDiff 的刷新点击 P50 同为 0.561 ms。主要耗时降幅来自增量提交。双向 yield 让宿主可以直接应答脚本请求，省去了共享事件收件箱和 getter。更新首个计数时只提交 13 字节动态标题，切换选项为 10 字节，重复选择为 0。这些数字不包含事件、计数回复、命令头或 VM 内部复制。首挂仍超过 120 Hz 的 8.33 ms 单帧预算。

[计时](../../../experiments/plico/diff/exchange/time.csv) · [分配](../../../experiments/plico/diff/exchange/alloc.csv) · [动态标题](../../../experiments/plico/diff/exchange/transfer.csv)
