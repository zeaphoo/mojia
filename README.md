# mojia

**A GNOME-like Linux desktop that is actually lightweight — with a built-in Chinese input method.**

Rust + Wayland (Smithay) + GTK4. One repository, one `cargo build`: the compositor,
the shell, the session, the input method, and the daily apps all live here.

![mojia shell](docs/images/m3-scene.png)

## Why mojia

- **GNOME habits, much less machinery.** Top bar, Overview, app grid, workspaces,
  quick settings, notifications, OSD and a lock screen — the workflow you already
  know, without `gnome-shell` + JS extensions + a dozen daemons behind it.
- **A real Wayland compositor, written from scratch.** Smithay-based, stacking
  windows with edge snapping, native XWayland for X11 apps, idle CPU at 0.
- **Chinese input built in.** A Rust pinyin engine plus two frontends: an IBus
  engine (works on GNOME/KDE today) and a native `zwp_input_method_v2` frontend
  with a self-drawn candidate window (used by mojia itself). Types in CJK out of
  the box — no extra install step, no `fcitx` vs `ibus` decision to make.
- **Batteries included, same discipline.** Terminal, file manager, web browser and
  settings center are first-class citizens of this repo, each with a
  display-free core layer and its own test suite (1000+ tests in the workspace).
- **Nothing exotic in the dependencies.** Rust, GTK4, libadwaita, libinput, DRM/GBM/EGL.

## What works today

| | |
|---|---|
| Compositor | Wayland native, XWayland, dmabuf, layer-shell, xdg-popup, screencopy, DPMS, multi-output, DRM/KMS backend (modeset + page flip), nested mode for development |
| Shell | Top bar (workspace / clock / vitals / tray), Dock (pinning, reorder, auto-hide, thumbnails), Alt-Tab with previews, Overview (app grid, search, window thumbnails, drag across workspaces), notification center, OSD, lock screen (PAM) |
| Input method | `text-input-v3` + `input-method-v2` in the compositor; pinyin engine, user dictionary, candidate window, IBus frontend for other desktops |
| Apps | `mojia-terminal` (VTE, tabs, split-off), `mojia-files` (tabs, trash, search, batch rename), `mojia-web` (WebKitGTK, tab groups, split view, private window), `mojia-settings` (25 panels, dconf-backed), `mojia-viewer` (image viewer, V4: LOD zoom/pan, filmstrip, non-destructive crop/rotate + undo, annotations with mosaic/redaction, save-a-copy & clipboard), `mojia-text` (GtkSourceView, tabs, find/replace, encoding & newline handling, read-only hex view for binaries) |

Screenshots: [Overview](docs/images/m3-overview-appgrid.png) ·
[Lock screen](docs/images/m4-lock.png) ·
[Settings](docs/images/s0-settings-appearance.png) ·
[Files](docs/images/f6-files.png) ·
[Browser](docs/images/w3-web-split.png) ·
[Terminal](docs/images/t1-tabs.png)

## Try it

```bash
sh scripts/setup-deps.sh        # builds libgtk4-layer-shell into ~/.local/mojia (no root)
. scripts/env.sh                # gsettings schemas + PATH
cargo build

MOJIA_MOD_KEY=ctrl ./target/debug/mojia-session   # run nested inside an existing desktop
cargo test --workspace
```

On a bare TTY the same build can take over DRM/KMS:

```bash
scripts/go-drm.sh               # start a DRM session on your own VT
scripts/drm-report.sh           # summarize the log + PNG snapshot (ASCII only)
```

Default modifier is `Super`; use `MOJIA_MOD_KEY=ctrl` when running nested.

## Documentation

Design notes and milestone records are in [`docs/`](docs) — architecture,
window management, protocols, lock screen, input method, and one doc per
component (`docs/ime/README.md` for the input method). The long, chronological
development log lives in [`README.devlog.md`](README.devlog.md).

## Status

Early development, self-hosting on the author's machine. The compositor and shell
run on DRM with real hardware today; the greeter / installable image is planned.
APIs and config keys can still change.

## License

Binaries (compositor, session, greeter): GPL-3.0-or-later.
Shared library crates: MIT OR Apache-2.0.

---

# mojia（中文）

**一个更好用、但更轻量的 GNOME 风格 Linux 桌面 —— 自带中文输入法。**

Rust + Wayland（Smithay）+ GTK4。一个仓库、一次 `cargo build`：合成器、Shell、
会话、输入法、日常软件都在这里。

![mojia 桌面](docs/images/m3-scene.png)

## 为什么做 mojia

- **熟悉的手感，更少的机械。** 顶栏、Overview、应用网格、工作区、快捷设置、
  通知、OSD、锁屏 —— 你在 GNOME 上会用的东西都在，但背后没有 `gnome-shell`
  + JS 扩展 + 一堆守护进程。
- **真·自研 Wayland 合成器。** 基于 Smithay，浮动叠放窗口 + 边缘吸附，
  原生 XWayland 兼容 X11 应用，空闲 CPU 占用 0。
- **中文输入法开箱即用。** Rust 写的拼音引擎 + 两个前端：IBus 引擎
  （今天就能在 GNOME/KDE 上用）和原生 `zwp_input_method_v2` 前端（自绘候选窗，
  mojia 自己用）。装完就能打中文，不用再纠结装 fcitx 还是 ibus。
- **自带日常软件，且纪律一致。** 终端、文件管理器、浏览器、设置中心都在同一个
  仓库里，每个都有不依赖显示的纯逻辑层和自己的测试（工作区 1000+ 个测试）。
- **依赖不花哨。** Rust、GTK4、libadwaita、libinput、DRM/GBM/EGL。

## 现在已经能用

| | |
|---|---|
| 合成器 | Wayland 原生、XWayland、dmabuf、layer-shell、xdg-popup、截图、DPMS、多输出、DRM/KMS 后端（真 modeset + 页翻转）、开发用 nested 模式 |
| Shell | 顶栏（工作区 / 时钟 / 系统监视 / 托盘）、Dock（固定、拖拽重排、自动隐藏、悬停缩略图）、带缩略图的 Alt-Tab、Overview（应用网格、搜索、窗口缩略图、跨工作区拖拽）、通知中心、OSD、锁屏（PAM） |
| 输入法 | 合成器内 `text-input-v3` + `input-method-v2`；拼音引擎、用户词库、候选窗、给别的桌面用的 IBus 前端 |
| 应用 | `mojia-terminal`（VTE，标签，分离标签）、`mojia-files`（标签、回收站、搜索、批量重命名）、`mojia-web`（WebKitGTK，标签组、左右分屏、隐私窗口）、`mojia-settings`（25 个面板，dconf 驱动）、`mojia-viewer`（看图，V4：LOD 缩放/平移 + 胶片条 + 非破坏裁切/旋转与撤销 + 标注（含马赛克/遮挡）+ 另存副本与剪贴板）、`mojia-text`（GtkSourceView，标签、查找替换、编码与换行、二进制只读 hex 视图） |

截图：[Overview](docs/images/m3-overview-appgrid.png) ·
[锁屏](docs/images/m4-lock.png) ·
[设置](docs/images/s0-settings-appearance.png) ·
[文件管理器](docs/images/f6-files.png) ·
[浏览器](docs/images/w3-web-split.png) ·
[终端](docs/images/t1-tabs.png)

## 试一下

```bash
sh scripts/setup-deps.sh        # 把 libgtk4-layer-shell 编到 ~/.local/mojia（不需要 root）
. scripts/env.sh                # gsettings schema + PATH
cargo build

MOJIA_MOD_KEY=ctrl ./target/debug/mojia-session   # 在现有桌面里 nested 跑
cargo test --workspace
```

在裸 TTY 上，同一份构建可以直接接管 DRM/KMS：

```bash
scripts/go-drm.sh               # 在自有 VT 上起一个 DRM 会话
scripts/drm-report.sh           # 提炼日志要点 + PNG 快照（只输出 ASCII）
```

默认修饰键是 `Super`；nested 跑时用 `MOJIA_MOD_KEY=ctrl`。

## 文档

设计文档与里程碑记录都在 [`docs/`](docs)：架构、窗口管理、协议、锁屏、输入法，
以及每个组件一份文档（输入法见 [`docs/ime/README.md`](docs/ime/README.md)）。
按时间顺序的长篇开发日志在 [`README.devlog.md`](README.devlog.md)。

## 状态

早期开发中，作者自己的机器上已经日常自用。合成器与 Shell 目前能在真机 DRM 上跑；
登录管理器和可安装镜像还在计划里。API 和配置键仍可能变化。

## 许可证

二进制（合成器 / 会话 / greeter）：GPL-3.0-or-later。
共享库 crate：MIT OR Apache-2.0。

---

## Repository topics

`linux-desktop` · `desktop-environment` · `wayland` · `wayland-compositor` ·
`rust` · `gtk4` · `libadwaita` · `smithay` · `gnome` · `input-method` ·
`chinese-input` · `ime` · `pinyin` · `ibus` · `xwayland` · `linux`

<!--
Suggested topics (paste into repo settings):
linux-desktop, desktop-environment, wayland, wayland-compositor, rust, gtk4,
libadwaita, smithay, gnome, input-method, chinese-input, ime, pinyin, ibus,
xwayland, linux

gh repo edit zeaphoo/mojia --add-topic linux-desktop,desktop-environment,wayland,wayland-compositor,rust,gtk4,libadwaita,smithay,gnome,input-method,chinese-input,ime,pinyin,ibus,xwayland,linux
-->
