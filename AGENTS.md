# AGENTS.md

## 项目概述

rvw 是一个 Rust 图片浏览器（参考 voidImageViewer），首要目标是**速度和流畅度**。
主平台 Windows，代码保持跨平台。技术栈：eframe/egui 0.35（wgpu 后端）+ image crate。

## 常用命令

```sh
cargo build --release   # 构建（release profile: lto + codegen-units=1）
cargo test --release    # 单元测试（imagelist/loader/thumbs/slideshow/settings/fonts）
cargo check --all-targets
```

不要运行 GUI 主程序做验证（无头环境开不了窗口）；以 build + test 为准。

## 架构关键点（改动前必读）

- **eframe 0.35 的 App trait 拆分为 `logic(ctx, frame)`（非绘制）和 `ui(ui, frame)`（纯绘制）**。
  输入处理、loader poll、动画时钟在 `logic`；所有绘制在 `ui`。不要在 `ui` 里做耗时逻辑。
- **主线程绝不解码**。解码在后台 worker 线程，结果经 mpsc 返回；worker 完成时调用
  `egui::Context::request_repaint()` 唤醒 UI——去掉这行会导致解码结果卡住不显示。
- **缩放/平移/旋转只改绘制变换**（view.rs + 4 顶点 mesh），每帧零解码零重采样，不要引入按帧重采样。
- LRU 缓存按**字节数**限额（主图 512MB / 缩略图 128MB）；删除文件时必须同步清理
  loader/thumbs 缓存、GPU 纹理和 play_order（参考 `delete_current`）。
- 幻灯片随机模式用洗牌排列（PlayOrder）：任何改变列表或当前索引的操作
  （打开/删除/手动翻页/点缩略图）都要调用 `rebuild_play_order()`，洗牌推进本身除外。

## 已知坑

- `image::imageops::thumbnail` **不保持宽高比**（强制拉伸到指定尺寸）——必须先算等比目标尺寸。
- egui 内置字体无 CJK 字形，中文靠 fonts.rs 加载系统字体（Windows 雅黑/等线，.ttc 取 face 0）。
- egui 0.35 无 `raw_scroll_delta`，用 `smooth_scroll_delta`；滚轮缩放因子 `1.002^scroll`。
- GIF 帧可能是子矩形，loader 已统一合成到公共画布，新增解码路径需保持同样处理。

## 代码约定

- 代码注释、commit message 用英文（UI 文案用中文）；风格与既有文件保持一致。
- 最小改动原则：不做无关重构、不加投机性抽象。
- 新功能需配单元测试（纯逻辑部分：排序/计时/排列/序列化），并更新 F1 帮助浮层、
  main.rs 顶部按键说明、README 快捷键表。
- 持久化设置加在 `settings.rs`（serde default），同步更新 round_trip 测试。
- 不要 `git commit`/`push`，除非用户明确要求。
