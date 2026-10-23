# macOS 窗口关闭与全屏行为讨论

## 当前方案

应用以系统托盘常驻。Cmd+Q 与托盘「退出」走 `cx.quit()`。红叉不退出进程：

- 非全屏：拦截关闭，用 AppKit `orderOut:` 隐藏同一个窗口。托盘「显示主窗口」再把它激活。这样不显示 Dock 最小化缩略图，也避开 GPUI 销毁窗口时可能出现的 Touch Bar observer 异常。
- 全屏：允许关闭，行为与 Docker Desktop 一致，见下一节。

### 全屏关闭（与 Docker Desktop 相同：销毁窗口）

本机实机确认：对仍在原生全屏 Space 的窗口直接 `orderOut:` 会留下**黑屏全屏桌面**（与 Electron [#6033](https://github.com/electron/electron/issues/6033) 一致）。先 `toggle_fullscreen` 再隐藏则会先把窗口缩回桌面，再让它消失。

Docker Desktop 的红叉不走隐藏。安装包里的 `app.asar` 对 `close` 没有 `preventDefault()`，也没有 `setFullScreen(false)`。窗口被真正关掉，AppKit 把全屏 Space 和窗口一起收掉，所以看起来是直接退出。它把 `isFullScreen` 存下来，下次新建窗口时在显示前 `setFullScreen(true)`。

本应用的全屏红叉同样允许关闭，但托盘唤回时不恢复全屏：

1. `on_window_should_close` 返回 true，窗口销毁，Space 随之拆除；
2. 托盘「显示主窗口」发现没有窗口，用普通 `WindowBounds::Windowed` 新建一个。

非全屏红叉仍 `orderOut:` 隐藏同一个窗口。全屏必须销毁，否则无法去掉「先退出全屏再隐藏」的两步动画。

销毁会走到 GPUI `MacWindow::drop`：它立刻丢掉 AccessKit 的 `SubclassingAdapter`，内容视图的类被换回 `NSView`，原来的 KVO 注册一起消失。下一次显示周期里 AppKit 的 `-[_NSTouchBarFinderObservation invalidate]` 仍对 `nextResponder` 调用 `removeObserver:`，抛出 `NSRangeException`。异常穿过 QuartzCore 的 C++ 帧，进程被终止（[zed#64819](https://github.com/zed-industries/zed/issues/64819)）。上游修复尚未进入正在使用的 gpui-pre 0.3.9。

应用侧在启动时（以及全屏关闭前再试一次，私有类可能晚注册）把 `_NSTouchBarFinderObservation` 自己的 `invalidate` 换成包装：原实现照常执行，抛出的异常被接住。观察者其实已经不在了，接住这次重复注销不会留下半拆的窗口，Space 仍随窗口拆除。

## 方案取舍

| 方案 | 优点 | 风险或代价 |
| --- | --- | --- |
| 非全屏隐藏、全屏销毁（当前） | 全屏红叉直接收掉 Space；非全屏仍保留同一窗口 | 全屏关闭会新建窗口。销毁触发的 Touch Bar `NSRangeException` 由 `invalidate` 包装接住，进程不退出 |
| 全屏也先退出再隐藏 | 不销毁窗口，工作区句柄保留 | 红叉会先播放退出全屏，再隐藏窗口 |
| 一律最小化 | 使用 GPUI 原生 API；窗口句柄保留 | Dock 显示最小化窗口 |

## 后续改进方向

1. 用 macOS 实机覆盖：普通窗口关闭后托盘唤回、全屏红叉不先缩回桌面、唤回后是普通窗口、Cmd+Q 仍退出进程。
2. 全屏销毁触发的 Touch Bar 异常已在应用侧接住。GPUI 若合入 [zed#65186](https://github.com/zed-industries/zed/pull/65186)（不再用 AccessKit 动态子类），可以去掉这层包装。

## 验收要点

- 非全屏关闭后窗口消失，应用仍在托盘中；「显示主窗口」恢复原窗口和工作区状态（窗口模式）。
- 全屏关闭：窗口和全屏 Space 一起消失，不先缩回普通窗口；托盘唤回后新建一个普通窗口，不进入全屏。
- Cmd+Q 和托盘「退出」仍退出整个应用，不被窗口关闭拦截逻辑阻止。
