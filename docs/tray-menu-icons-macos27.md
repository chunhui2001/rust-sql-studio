# 托盘菜单图标：macOS 27 默认隐藏菜单项图片

> 记录日期：2026-10-22。状态：macOS 已解决并经真机截图验证；
> Windows/Linux 图标已改走 muda 跨平台 API（见文末备注），待真机回填。
> 相关代码：`src/ui/tray.rs`（`Tray::build` 传图 +
> `fix_up_menu_item_images`）。

## 症状

应用系统托盘菜单的两项（「显示主窗口」「退出 Rust SQL Studio」）在 macOS 27
（Darwin 27）上不显示左侧图标，连占位空白都没有，标题紧贴菜单左缘。
托盘本身的菜单栏图标、菜单标题与点击行为一切正常。

## 根因

macOS 27 起 AppKit 改变了 NSMenu 的图片可见性策略：

- 链接 macOS 26 SDK 的应用：NSMenuItem 的 SF Symbol 图片默认隐藏；
- 链接 **macOS 27 SDK** 的应用：连非符号（位图）图片也默认隐藏。

本机以 Xcode 27 / macOS 27 SDK 构建，正属第二类。图片数据其实一直设置成功，
只是被系统策略整体抑制渲染。官方出口是 macOS 27 新增的属性
`NSMenuItem.preferredImageVisibility`，设为 `.visible` 即强制显示。

枚举原值（`NS_ENUM(NSInteger, NSMenuItemImageVisibility)`，
`API_AVAILABLE(macos 27.0)`，源自 macOS 27 SDK 头文件）：

| 值 | 含义 |
| --- | --- |
| `NSMenuItemImageVisibilityAutomatic = 0` | 系统决定（默认，即藏图策略） |
| `NSMenuItemImageVisibilityVisible = 1` | 始终显示 |
| `NSMenuItemImageVisibilityHidden = 2` | 始终隐藏 |

## 弯路清单（均已真机证伪，后续会话勿重试）

在定位到系统策略之前，前后五轮尝试全部「不显示」，且每轮都有读回证据
证明图片确实设上了（PNG 数据非空、读回 18×18、`itemArray` 与标题正确）：

1. muda `IconMenuItem` 构造器传图 + `set_icon_templated`；
2. objc 绕开 muda 直设 `setImage:`（PNG → NSImage、18pt、模板）；
3. AppKit 内置图 `NSActionTemplate` 二分对照（同样不显示，排除图像内容问题）；
4. 标题加 ★ 标记做身份实验（证明屏幕上的菜单就是这批菜单项）；
5. `setImage:` 后补发 `itemChanged:`（排除布局缓存问题）；
6. 手工 `NSMenuItem` 在加入菜单前设图 + 转发 `customAction:`（排除设图时机问题）。

六轮全灭且证据一致，正是「与内容、时机、身份都无关」的系统级抑制特征。

## 最终方案

菜单项改用 muda 跨平台的 `IconMenuItem::with_id` 传图（同一份 RGBA 像素经
`Icon::from_rgba` 转换，Win/Linux/macOS 共用），macOS 侧再补两步
（`src/ui/tray.rs` 的 `fix_up_menu_item_images`，仅
`#[cfg(target_os = "macos")]`）：

0. muda 的 RGBA 图标是普通位图，不随菜单状态变色：须对每项现有图
   `setTemplate: YES` 标为模板图，AppKit 才按 alpha 蒙版自动着色
   （普通态黑、hover 蓝底高亮时白、深色菜单时白）。缺此步时图标在
   蓝色高亮上仍是黑色、几乎看不见。

1. 图标像素由同文件的 `render_icon`（数据库圆柱，托盘与关于框共用字形）与
   `power_icon_rgba`（电源符号）以 36px（`MENU_ICON_SIZE`）栅格化，与平台无关；
2. 经 `menu.ns_menu()` 取原生 `NSMenu`，对每一项发送（带版本守卫，
   旧系统无此 selector，直接发消息会崩）：

```rust
let responds: BOOL =
    msg_send![item, respondsToSelector: sel!(setPreferredImageVisibility:)];
if responds == YES {
    // NSMenuItemImageVisibilityVisible
    let _: () = msg_send![item, setPreferredImageVisibility: 1isize];
}
```

历史注记：定位根因期间，macOS 侧曾用 objc 直设 `setImage:`（RGBA → PNG →
NSImage、18pt 模板）加同一 visibility 补丁，同样有效；跨平台统一后设图改由
muda 承担，objc 只剩 visibility 一步。若 muda 在 macOS 的设图日后失效，
回退直设图即可（配方见上，PNG 编码仍在同文件 `png_bytes`）。

## 跨平台备注

- Windows/Linux 不受 macOS 27 策略影响，`preferredImageVisibility` 亦不存在。
  2026-10-22 起两平台与 macOS 共用 muda `IconMenuItem::with_id` +
  `Icon::from_rgba` 传图（黑像素位图；Windows 转 HBITMAP、Linux 走 GTK 图片
  菜单项、macOS 仍需上面的 visibility 补丁）。Linux 部分桌面环境有全局
  「菜单不显示图标」设置，属系统策略，应用层无解。
- 本机只有 macOS 且未装交叉编译 target，Win/Linux 只做到代码层跨平台，
  图标效果须在对应系统真机验证后回填本节，不能以编译通过为准。

## 参考

- 《Menu Item Images Disappear in macOS 27 and iPadOS 27》：
  https://blakecrosley.com/blog/menu-images-hidden-macos-27
- Apple Developer Forums #832718（AppKit 工程师解释 automatic 策略）：
  https://developer.apple.com/forums/thread/832718
- dotnet/macios 的 macOS 27 SDK 头文件 diff（枚举原值与可用性标注）：
  https://github.com/dotnet/macios/wiki/AppKit-macOS-xcode27.0-b3
