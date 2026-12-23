# 编辑器更新面板

![Plico 从本地 HTTP 服务读取更新记录](../../../experiments/plico/updates.png)

在 Tyle 仓库根目录启动一个仅监听本机的 HTTP 服务。示例文件中的版本号是演示数据。

```sh
python3 -m http.server 8765 --bind 127.0.0.1 --directory experiments/plico/feed
```

在另一个终端从同一目录构建并运行。需要 Rust、本地 Plico 源码和图形会话。

```sh
export PLICO_TARGET_DIR="$PWD/target/plico-updates"
app=$(bash experiments/plico/build.sh updates "$HOME/code/projects/plico")
"$app" http://127.0.0.1:8765/latest.json
```

窗口挂载时会发起 GET。修改 [latest.json](../../../experiments/plico/feed/latest.json) 后点 Refresh 即可看到变化。停掉服务可观察错误，重新启动后可重试。构建脚本先在临时工作区运行测试，其中的 HTTP 测试自建随机端口的服务，无需手动启动服务器或打开窗口。

## 代码分工

- [updates.tyl](../../../experiments/plico/updates.tyl) 声明面板、刷新和取消。无参数组件 `counter()` 通过 `state(0)` 持有点击次数。HTTP 响应只替换 Feed，计数器继续使用同一个实例。UI 模块没有网络导入。
- [fetch.tyl](../../../experiments/plico/fetch.tyl) 通过可挂起导入读取发布信息，用 Tyle 解码 JSON，返回 Result。脚本不能指定 URL。
- [feed.rs](../../../experiments/plico/feed.rs) 用 Host::bind_async 将捕获 reqwest 客户端和地址的闭包绑定到 fetch_feed，自动生成挂起导入并检查授权。[updates.rs](../../../experiments/plico/updates.rs) 每次刷新用独立 VM 驱动 load，复用已编译模块及客户端。Tokio 负责 I/O，挂起的调用由 Plico 的 local_async 保存。Waker 通过 RebuildHandle 通知窗口，UI 线程恢复 VM，将结果合并到最新状态。测试检查点击只更新计数，响应更新消息和样式，同时保留计数。
- 每个面板只保留一次加载。刷新替换旧 Future，取消或卸载会丢弃它。已经发出的请求可能到达服务器。宿主只允许从受信任的启动参数选择 HTTP(S) 地址，禁用重定向和代理，超时 8 秒，响应体最多 64 KiB。不要将地址参数交给不可信脚本。
- 测试使用实际 TCP 连接，在收到请求后暂缓回复，验证点击、取消、晚到响应、HTTP 503、损坏的 JSON、过大的响应体和恢复。窗口截图使用本机 HTTP 服务和 Weston 虚拟显示器。未验证公网 HTTPS 或生产环境网络隔离。

## 脚本样式与宿主函数

```tyle
title(appTitle(), style: .{size: 28, weight: 700, accent: true});
text(s.message, style: .{accent: s.loading});
```

四种文本控件 `text`、`hint`、`heading`、`title` 都接受可选的第二个参数 `TextStyle`。字号和字重默认 0，沿用控件设置。显式非零值分别限制在 8–96 和 100–900。强调色来自 Plico 主题。样式字段可读取宿主状态或本地 Signal。每个样式表达式对应一项属性订阅。

`appTitle()` 由 Rust 调用 `Host::bind` 提供，两遍编译使用同一份绑定声明。普通 Rust 函数在 UI 线程同步执行，适合短小的只读操作。属性表达式可能重新求值，避免在其中写文件或发请求。异步请求使用上面的独立加载任务。
