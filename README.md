# Rust SQL Studio

纯 Rust 原生桌面数据库工作台。使用 [GPUI](https://www.gpui.rs/) / gpui-kit 构建，**不是** Electron，也不嵌入 WebView。

**[网站与路线图](https://chunhui2001.github.io/rust-sql-studio/)** ·
**[下载 v0.1.0](https://github.com/chunhui2001/rust-sql-studio/releases/tag/v0.1.0)** ·
**[源码](https://github.com/chunhui2001/rust-sql-studio)**

[![Release](https://img.shields.io/github/v/release/chunhui2001/rust-sql-studio)](https://github.com/chunhui2001/rust-sql-studio/releases)
[![macOS](https://img.shields.io/badge/macOS-12%2B-black)](https://github.com/chunhui2001/rust-sql-studio/releases)
[![Rust](https://img.shields.io/badge/rust-edition%202024-orange)](https://www.rust-lang.org/)

连接 **MySQL**、**PostgreSQL**、**SQLite**：管理连接、浏览对象树、编辑并运行 SQL、查看结果、改表结构。

<p align="center">
  <img src="docs/mvp-layout.png" alt="Rust SQL Studio 工作区布局" width="880" />
</p>

<p align="center"><sub>布局示意。实际界面随连接与主题变化。</sub></p>

## 安装

macOS 12+。按芯片下载安装包（[全部资源](https://github.com/chunhui2001/rust-sql-studio/releases/tag/v0.1.0)）：

| 芯片 | 磁盘镜像 | 安装包 |
| --- | --- | --- |
| Apple Silicon | [dmg](https://github.com/chunhui2001/rust-sql-studio/releases/download/v0.1.0/Rust-SQL-Studio-0.1.0-macos-arm64.dmg) | [pkg](https://github.com/chunhui2001/rust-sql-studio/releases/download/v0.1.0/Rust-SQL-Studio-0.1.0-macos-arm64.pkg) |
| Intel | [dmg](https://github.com/chunhui2001/rust-sql-studio/releases/download/v0.1.0/Rust-SQL-Studio-0.1.0-macos-x86_64.dmg) | [pkg](https://github.com/chunhui2001/rust-sql-studio/releases/download/v0.1.0/Rust-SQL-Studio-0.1.0-macos-x86_64.pkg) |

安装包目前为 ad-hoc 签名。若系统拦截，在「隐私与安全性」中允许打开。

从源码运行：

```bash
cargo run
```

打出 Apple Silicon 与 Intel 两套 `.dmg` / `.pkg`：

```bash
make package
```

产物在 `dist/`。需要 Rust stable（edition 2024；已在 1.100 验证）与 macOS 上的 Xcode Command Line Tools。

## 功能

已在 v0.1.0 提供：

- **连接** — 新建 / 编辑 / 测试；密码可选写入本地 SQLite；托盘切换连接
- **对象树** — 库 / 表 / 列按需加载；搜索；双击打开表；拖拽表名或列名
- **SQL 编辑器** — 行号、语法高亮、格式化、当前语句运行、补全、变量
- **结果** — 筛选与排序、单元格编辑、插入删除行、CSV / SQL / Excel 导出、EXPLAIN
- **表结构** — 编辑列与索引，生成 `ALTER` / `CREATE TABLE`，确认后执行
- **工作区** — 历史与收藏、面板布局记忆、结果表全屏

规划中：SSH / TLS、查询取消传到服务器、Linux 与 Windows、ER 图。完整对照见[路线图](https://chunhui2001.github.io/rust-sql-studio/#roadmap)。

## 技术栈

| 层 | 选型 |
| --- | --- |
| GUI | gpui-kit 0.7（GPUI） |
| 高亮 | Tree-sitter SQL |
| 格式化 | sqlformat |
| 驱动 | sqlx 0.9（MySQL / PostgreSQL / SQLite，runtime-smol） |
| 本地数据 | 用户目录 SQLite |
| 托盘 | tray-icon |

## 架构

```text
src/ui/          工作区、对象树、编辑器、结果表、表结构、托盘
src/store/       连接、历史、收藏、布局
src/sql/         拆句、格式化、补全、筛选、ALTER / CREATE
src/db/          sqlx 适配层与元数据
src/export/      CSV / SQL / xlsx
```

分层说明与模块职责见[项目架构](https://chunhui2001.github.io/rust-sql-studio/#architecture)。

## 开发

```bash
cargo run          # 调试运行
make package       # 双架构 macOS 安装包
```

本地数据库默认在 `~/.config/studio.db`。勾选保存密码时，密码以明文写入该文件。

已知问题见 [TODO.md](TODO.md)。

## 许可

源码见本仓库。尚未指定开源许可证；使用前请确认。
