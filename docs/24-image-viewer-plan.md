# 24 · 图片查看与标注（mojia-viewer）：方案与实施计划

> 状态：**规划中**（没有代码）。本文件先把"编辑"这个词的边界、选型、分层、
> 交互、里程碑定死，落地时按 V0 → V6 走。
>
> 相关：`docs/01-analysis.md` §4 与 `docs/16-gap-analysis.md` 的非目标里没有图片查看器，
> 但 `docs/19`/`20`/`21`/`22` 立的规矩照用：**能复用系统能力的绝不自研**。
> 这次的"有边界的反转"是：**做「视图 + 非破坏调整 + 标注」，不做 paint** ——
> 没有图层、没有选区、没有画笔引擎、没有曲线/色阶。理由见 §1.2。
>
> 仓库内已有的实证：`crates/mojia-shell/src/screenshot.rs`（730 行）里已经有
> `crop()` 纯函数 + `cairo_pattern_of()`（RGBA → cairo ImageSurface）+ `texture_of()`
> （RGBA → `GdkMemoryTexture`）+ `save_png()` + 剪贴板，**本方案的渲染与导出路径
> 就是这条路的推广**，不是新发明。

## 1. 需求

### 1.1 要什么

| 维度 | 要什么 |
|---|---|
| 看图 | 打开（单文件/多文件/目录）、上一张下一张、胶片条、缩放（适应窗口 / 100% / 滚轮 / 捏合 / 双击切换）、平移、旋转、翻转、全屏、幻灯片 |
| 调整（非破坏） | 旋转 90°/90°·n、水平/垂直翻转、**裁切**、拉直（±15°，V5 可选）、缩放像素尺寸 |
| 标注 | 箭头、直线、矩形、椭圆、序号徽标、文字、自由笔、荧光笔、**马赛克/模糊**（遮挡敏感信息） |
| 编辑动作 | 撤销/重做、删除选中标注、选中后拖动/改色/改粗细 |
| 出口 | 另存副本（PNG/JPEG/WebP/AVIF）、复制到剪贴板、设为壁纸、"标注刚截的图"（与 Shell 截图流程衔接） |
| 信息 | 尺寸、格式、文件大小、EXIF（时间/相机/曝光）、缩放比例、"3 / 128" |
| 可移植 | 任意 GTK ≥ 4.14 的发行版能编译能跑；**不依赖** mojia 合成器 / 私有 IPC / libadwaita |
| 可维护 | 纯逻辑（op 栈、D4 规范化、裁切几何、命中测试、键位、保存决策、EXIF 归一化）抽到 `mojia-image-core`，**零 GTK**，能 `cargo test` |
| 明确不做（v1） | 图层 / 选区 / 画笔 / 曲线色阶 / RAW 解码 / 颜色管理 / 批处理 CLI / 插件系统 / PDF·EPS / 打印 / AI 抠图 |

### 1.2 为什么"编辑"必须是这个范围

真正的图像编辑器（GIMP、Krita）复杂度在**像素所有权与合成模型**：图层、混合模式、
选区、蒙版、颜色管理、像素级 undo、笔刷引擎。这些每一样都是万行级且互相纠缠。
相比之下，**用户对"看图软件里改一下"的真实需求是**：转正、裁掉多余部分、
画个圈写句话、发出去 —— 这四件事全部可以表达成**「原图的确定性变换 + 矢量标注列表」**，
即：

```text
输出像素 = render(原图像素, 几何变换, 标注列表)
```

这个模型的好处不是省事，而是**三条硬性质**：

1. **undo 免费**：变更的粒度是"op"而不是"像素"，撤销 = 弹一项重绘（§6）。
2. **导出与显示同一份代码**：屏幕上看到的就是导出的（§7），不会出现"导出后文字偏了"。
3. **原图永不被改**：默认另存副本（§10），失败路径不留半张图。

代价要说清楚：**所有"逐像素"的编辑都做不了**（污点修复、内容识别、色阶）。
这是刻意的取舍 —— 那些需求应该去 GIMP，而不是让看图软件长成 GIMP。

## 2. 关键决策（选错就要重写的五个）

| # | 决策 | 选择 | 另一条路为什么会痛 |
|---|---|---|---|
| D1 | **不做破坏性编辑** | 文档 = `源文件 + op 列表 + 标注列表`，导出时才落像素 | 边编辑边改像素：每次撤销要留全尺寸快照（24MP × 4B × 20 步 = 1.9 GB），且 JPEG 反复重编码肉眼可见劣化 |
| D2 | **单一渲染路径** | 显示/导出/缩略图/壁纸全走一个 `paint(cr, doc, view)`，差别只在 surface | 显示用 GPU 合成 + 导出用另一套代码：两套实现必然漂移，文字/线宽/采样不一致，只能靠人眼对账 |
| D3 | **渲染用 cairo，不用自研 GPU 管线** | `GtkSnapshot::append_cairo()` → gsk 负责上屏 | 自研 wgpu 管线（oculante 的路子）文本/IME/无障碍全部要重造，成本 ≈ 换一个 UI 工具包；cairo 已在 GTK 里，零新增依赖 |
| D4 | **解码器只认一个"归一化"出口** | `image` 为主 → 兜底 gdk-pixbuf（AVIF/HEIF/SVG）→ 统一成 `Frame{ RGBA8, 非预乘 }` | 两个解码器各写一套调用点：色彩/alpha/EXIF 行为不一致，bug 会散落在 UI 层 |
| D5 | **标注坐标永远在"成片像素空间"** | 先把几何变换烧成 `Frame`（D4 + 裁切），标注画在成片上 | 标注跟着"操作顺序"漂移（先裁再画 vs 先画再裁位置不同），是同类软件最经典的一类 bug |

## 3. 参考实现对照（抄什么、不抄什么）

| 项目 | 栈 | 抄什么 | 不抄什么 |
|---|---|---|---|
| **Loupe**（GNOME 46，Rust + GTK4） | 与本仓库同构，**最近的对照组** | 非破坏裁切/旋转的产品语义；双击切换 100%/适应；胶片条；解码**离开主线程** | 它的解码走 `glycin`（独立进程 + bwrap 沙箱，需额外系统包 `glycin-loaders`，本机 apt 有 1.0.1 但未安装）；它强依赖 libadwaita，我们不用（同 `docs/19` §2） |
| **Eye of GNOME (eog)** | C + GTK + gdk-pixbuf | 用 cairo 画整张图（**单一 cairo 路径的实证**）、插件式侧栏的边界感 | gdk-pixbuf 单一解码源（无 AVIF 写、无 JXL）；插件系统我们不碰 |
| **Gwenview** | C++/Qt，KIPI 插件 | **Document/View 分离 + QUndoStack** —— 我们 §6 的 undo 模型就是它的思路 | Qt 生态、KIPI 插件架构 |
| **digiKam / showFoto** | C++/Qt | 标注类工具的 UX 清单（箭头/序号/马赛克/文字样式） | 重型编辑器范围 |
| **satty** | Rust + Skia | **截图标注工具条**的交互模型（底部工具栏、色板、粗细档、Esc 即退）；"默认另存副本" | 单文档一次性导出的假设（我们要多图浏览） |
| **swappy** / **flameshot** | C+GTK / C++ Qt | 键盘流（快捷键覆盖全操作）、选区手柄的命中区放大做法 | 截图专用，没有浏览态 |
| **oculante** | Rust + wgpu | 大图性能做法：**LOD/预览纹理 + 只在需要时换全分辨率**、滚轮以光标为锚点缩放 | 自研 GPU 渲染栈（见 D3） |
| **nsxiv / sxiv / feh** | C/X11 | 键盘驱动 + **相邻帧预加载**（翻页零等待） | X11 原生绘制 |
| **ImageMagick** | C | op 语义（`-rotate`/`-flip`/`-crop` 的边界行为）与**导出兜底**（真出问题时可以 CLI 对账） | 不做 UI |
| **Apple Preview** | 闭源 | "JPEG 无损旋转"与"另存副本"的产品直觉 | 无损 JPEG 变换 v1 不做（§10.3） |

**有没有更好的现成方案？** 三条被认真考虑并否掉了：

| 方案 | 为什么不选 |
|---|---|
| 直接打包/窄 fork `loupe` | 它不是库（无 `pub` API 承诺）；Adw 依赖与本仓库路线冲突；我们的标注模型、裁切不变量、与 Shell 截图/壁纸的衔接都改不动。**但它的产品细节值得逐条抄** |
| 用 WebKitGTK + `<canvas>` 做（复用 `mojia-web-engine`） | 标注交互确实好写，但：① 大图（>24MP）在 canvas 里没有 LOD，内存与采样都失控；② 解码要过 JS 桥，首帧慢一个数量级；③ 导出质量取决于 canvas 采样。**除非将来要做"在线修图"形态，否则不划算** |
| 只写 `mojia-annotate`，看图交回 eog | 用户路径断裂（看完想标注要跳应用），且我们仍然要写裁切/旋转/LOD/导出 —— 省下的只有"翻页与胶片条"，那是几百行 |

所以定调：**自己写，但把 90% 的复杂度压在"文档模型 + 一条渲染路径"上，UI 层薄。**

## 4. 技术选型（本机实测对齐）

| 决策 | 选择 | 理由 / 实测 |
|---|---|---|
| UI | GTK4 **4.14+**，手写 CSS | `gtk4 0.11.5` + `glib/gio 0.22.11`（`Cargo.lock` 里现成），本机 `pkg-config gtk4` = **4.14.2** |
| libadwaita | **不用**（沿用 `docs/19` §2） | 本机只有 `libadwaita-1.so.0` 运行库，无 `.pc`/头文件；且 Loupe 的 Adw 强度正好是我们不需要的部分 |
| 绘制 | **cairo（`gtk::cairo`，已被 gtk4 crate re-export，0.22.11）** | 已验证 API：`Snapshot::append_cairo(bounds) -> cairo::Context`、`Snapshot::to_node()`、`gsk::Renderer::render_texture()`、`gdk::MemoryTexture::new()`、`Texture::download()` |
| 主解码 | **`image` 0.25**（纯 Rust，线程里跑） | 缓存里就有 `image 0.25.10` / `zune-jpeg 0.5.15` / `png 0.18` / `tiff 0.11` / `gif 0.14` / `qoi` / `exr`；支持 `image::Limits` 限内存 |
| 兜底解码 | **gdk-pixbuf 2.42.10**（AVIF/HEIF/SVG/ICO/ICNS/QOI 之外的冷门格式） | 本机 17 个 loader：`avif` `heif` `tiff` `webp` `svg` `ico` `icns` `bmp` `gif` `tga` `pnm` `qtif` `wmf` `xbm` `xpm` `ani` …；**没有 JXL loader**（见 §4.1） |
| 编码 | PNG（`png`/cairo-png）、JPEG（`image`，q≈90）、WebP、AVIF（`ravif 0.13`，缓存里有） | `image` 0.25 **能编 AVIF、不能解 AVIF** —— 正好与 gdk-pixbuf 的 loader 互补 |
| EXIF | **`kamadak-exif 0.6.1`**（只读） | 只需要 orientation + 时间/相机/曝光，不写回 EXIF（§10.4） |
| 文字标注 | **Pango + pangocairo**（系统字体，fontconfig 匹配） | 与 GTK 同源；本机 `pangocairo` 已就位；不做字体内嵌（§14 R8） |
| LOD 缩放 | `image::imageops::resize`（CatmullRom/Lanczos3）在**工作线程**生成 | 生成一次用很久；cairo 直接缩小 >4× 的采样质量不够（会摩尔纹），必须预降采样 |
| 配置 | **TOML**：`~/.config/mojia/viewer/config.toml` | 与 terminal/files 一致；只读 GNOME 默认值作参考，不写回 |
| 语言/工程 | edition 2021、`rust-version 1.79`、workspace 依赖优先、GPL-3.0-or-later（core 双许可） | 与仓库一致（`mojia-files-core` 就是 `MIT OR Apache-2.0`） |

**新增依赖（全部已在 `~/.cargo` 缓存里，且不与 gtk4/glib 版本冲突）**：
`image 0.25`、`kamadak-exif 0.6`、`toml 0.8`、`async-channel 2`；AVIF 导出时加 `ravif 0.13`。

### 4.1 格式支持矩阵（实测，别写"支持所有格式"）

| 格式 | 解码 | 编码 | 走哪条路 |
|---|---|---|---|
| PNG / JPEG / BMP / TGA / PNM / QOI / HDR / EXR / DDS | ✅ | PNG/JPEG ✅ | `image` |
| GIF / WebP / TIFF | ✅ | WebP ✅ | `image`（动图 v1 只取首帧，§15） |
| AVIF | ✅ | ✅ | 解：gdk-pixbuf（`libpixbufloader-avif.so`）；编：`ravif` |
| HEIF/HEIC | ✅ | ❌ | gdk-pixbuf（`libpixbufloader-heif.so`，本机 libheif 1.17） |
| SVG | ✅ | ❌ | `resvg 0.47`（`gdk-pixbuf` 的 svg loader 也能，但我们需要指定渲染尺寸，resvg 更可控） |
| **JPEG XL** | ⚠️ **不支持** | ❌ | 系统有 `libjxl.so.0.7`，但**没有 gdk-pixbuf loader，`image` 也不支持** → v1 明确报"不支持 jxl"，别假装有 |
| RAW（CR2/NEF/ARW…） | ❌ | ❌ | 系统有 `libraw.so.23`，但 v1 不做（§15） |

### 4.2 内存预算（这是真正的硬约束）

| 图 | RGBA8 全尺寸 | 全 LOD（×1.33） | 结论 |
|---|---|---|---|
| 12MP 手机照（4032×3024） | 48 MB | 64 MB | 随便开 |
| 24MP（6000×4000） | 96 MB | 128 MB | 默认预算内 |
| 50MP（8192×6144） | 196 MB | 261 MB | 只保留 full + preview |
| 100MP（12288×8192） | 393 MB | 523 MB | **必须裁剪 LOD 策略**（§7.4） |

默认 `image_budget = 512 MB`，超预算降级为 `full + 1/8 preview` 两级，
并在信息面板标"高分辨率图，缩放 100% 时按需加载"。

## 5. 架构

```text
crates/mojia-image-core            # 纯逻辑，零 GTK（许可 MIT OR Apache-2.0）
├── doc.rs            Document / Frame / 不变量
├── geom.rs           D4 群、裁切几何、坐标映射（纯函数，重点单测）
├── ops.rs            op 类型与规范化、裁剪对标注的重映射
├── marks.rs          Mark 类型、命中测试、包围盒
├── undo.rs           撤销栈（可合并的编辑）
├── decode.rs         格式探测 + EXIF orientation → 归一化 Frame
├── save.rs           导出决策（格式/质量/目标路径/冲突后缀）、原子写
├── exif.rs           只读元数据（展示用）
├── keys.rs           键位表（可测）
└── config.rs         TOML 配置

crates/mojia-viewer                # GTK4 界面
├── main.rs           GApplication + 命令行（文件列表、--annotate、--set-wallpaper）
├── window.rs         headerbar / 状态栏 / 拖放 / 单实例
├── canvas.rs         自绘 GtkWidget：append_cairo → paint()，手势与命中测试
├── render.rs         paint(cr, doc, view) —— **唯一的绘制实现**
├── lods.rs           LOD 金字塔生成与选择（工作线程）
├── decode_glue.rs    image / gdk-pixbuf 归一化到 core::Frame
├── toolbar.rs        标注工具条（satty 式）
├── filmstrip.rs      底部胶片条
├── info.rs           信息/EXIF 面板
└── style.css
```

依赖方向与 `mojia-files` 完全同构：

```text
mojia-viewer → mojia-image-core → image / kamadak-exif / toml   （+ 可选 resvg / ravif）
             → gtk4/gdk4/cairo/pango（系统库）
```

**界面层不直接解码、不算坐标**（和 `docs/20` §4.6 的纪律一致：语义只在 core）。

### 5.1 数据流（打开一张图）

```text
打开路径 ──主线程──► decode_glue::probe()            # 格式/尺寸/EXIF，只读头部，快
                    │
                    ├─► 工作线程: decode → Frame(RGBA8 非预乘)
                    │        └► LOD 金字塔（full / 1/2 / 1/4 / 1/8，按预算）
                    │
                    └─► 主线程: Frame → lod::Surface（cairo ImageSurface，一次）
                                 → 首帧上屏（"适应窗口"）
                            ↓ 同时
                    预加载 前一张 / 后一张（仅头部 + 小 LOD）
```

**每个 LOD 只做一次 RGBA→cairo surface 的转换**（cairo 是预乘 ARGB32，小端上是 BGRA 字节序，
`mojia-shell/src/screenshot.rs::cairo_pattern_of()` 已有可用实现，**但那里把 alpha 写死成 0xff，
我们要保留 alpha 并做预乘**）。这一步不做预乘会导致半透明像素在缩放时发灰。

## 6. 文档模型：非破坏 op 栈

```rust
pub struct Document {
    pub source: PathBuf,
    pub media: Media,        // 原始尺寸、格式、文件大小、EXIF（只读）
    pub frame: Frame,        // 规范化后的几何（体积恒定为几百字节）
    pub marks: Vec<Mark>,    // 标注，画在 frame 的像素空间里
}

pub struct Frame {
    pub size: (u32, u32),    // 成片尺寸（裁切 + 缩放之后）
    pub d4: D4,              // 旋转/翻转合取（8 元素二面体群）
    pub crop: RectI,         // 在"已定向"图中的像素矩形
    pub scale: Option<(u32, u32)>, // 像素尺寸放大/缩小（导出用）
}
```

### 6.1 为什么几何必须是 D4 + 裁切，而不是"op 列表按顺序回放"

如果几何是 `Vec<Op>` 顺序回放：

- `旋转90 → 裁切 → 再旋转90` 时，裁切矩形所在坐标系已经变了，第二刀会切错地方；
- 撤销一步 `旋转` 后，后面的 `裁切` 语义悄悄变了；
- 无法回答"现在这张图到底多大"（每次都要回放）。

**旋转/翻转的合取是封闭的**：它们是二面体群 D4 的 8 个元素，任意组合仍是其中之一
（`rotate(90) ∘ flipH = flipV ∘ rotate(90)` 之类）。所以把它们折叠成**一个元素**，
裁切始终记在"已定向"坐标系里，`size = crop.size`（或 scale）。撤销只需保存 60 字节的
`Frame` 快照 —— 这是 D1/D5 能成立的支点。

### 6.2 不变量（写进 core 的单元测试）

| # | 不变量 | 落在哪 | 状态 |
|---|---|---|---|
| 1 | `frame.size == crop.size`（任何时刻） | `frame::tests::size_is_always_the_crop_size` | ✅ V2 |
| 2 | 标注坐标永远在成片空间内，改裁切时重映射 | `doc::marks_follow_the_geometry` / `crop_translates_and_drops_marks` | ✅ V3 |
| 3 | `doc.marks` 的 z 序 = 数组序 | `Document::marks` 只追加；命中测试从后往前 | ✅ V3 |
| 4 | 撤销/重做后状态**逐字段**回到原值 | `doc::tests::undo_redo_restores_the_frame_exactly` | ✅ V2 |
| 5 | 渲染尺寸恒等于 `frame.size`，且**屏幕与导出逐像素一致** | `frame-render` + 自检里的"屏幕 == 导出（1:1，差异 0）" | ✅ V4 |

### 6.3 撤销栈

| 变更 | 入栈粒度 | 备注 |
|---|---|---|
| 旋转/翻转 | 一次点击 | 只存前后 `Frame` |
| 裁切 | 松手时一次 | 拖动期间只更新预览 |
| 标注新增/删除/改属性 | 一次操作 | 只存 `Mark` 的前后值 |
| 标注拖动/缩放 | **松手时合并成一条** | 与 Gwenview/QUndoStack 的 `mergeWith` 同思路 |
| 导出/保存 | 不入栈（不可撤销，故不放进"编辑"语义） | 见 §10 |

栈上限 200 步，超了丢最旧（几何快照小，内存无压力；标注也小）。

## 7. 渲染：一条 cairo 路径

### 7.1 一个函数，三个调用点

```rust
/// 唯一的绘制实现。cr 的原点 = 成片左上角，单位 = 成片像素。
pub fn paint(cr: &cairo::Context, doc: &Document, lods: &LodSet, view: &View);
```

| 调用点 | surface | 变换 |
|---|---|---|
| 屏幕 | `snapshot.append_cairo(visible_rect)` 给的 cr | 先 `cr.translate/scale` 到视口，再画 |
| 导出 | `ImageSurface::create(PNG/ARGB32, w*k, h*k)` | `cr.scale(k, k)`，k 由导出尺寸决定 |
| 缩略图 / 壁纸 | `ImageSurface` 或 gdk-pixbuf 目标 | 同导出，k 很小 |

屏幕上"缩放/平移"不是改绘制，而是改 `View { zoom, pan }`，`paint()` 只认它 ——
**所以"屏幕上看到的"和"导出的"结构上不可能不一致**（D2）。

### 7.2 `append_cairo` 的两个必须知道的点（落地时先验证）

1. **`bounds` 决定栅格化区域**：gsk 会把 cairo 节点整成一张 texture，
   所以 `bounds` 必须传**可见矩形**（而不是整张图），否则一张 100MP 图缩放时会尝试
   分配几十 GB 纹理。做法：`bounds = 视口 ∩ 图像可见区`，然后
   `cr.translate(-bounds.x + offset…)` 把图像对齐。
2. **每帧只画一遍**：`paint()` 不应该被无条件每帧调用 —— 我们的 widget 只在
   `doc`/`view`/`marks` 变化时 `queue_draw()`。
   **V1 实测（§19.2）**：配合 LOD + `Bilinear` 之后，5 档缩放（适应窗口/50%/100%/200%/400%，
   1100×700 视口，每帧都换平移）的 p99 是 **1.5–2.0 ms**，远低于 8 ms 预算 ——
   所以"整帧 texture + `GskTransform`"这个优化**不做了**，复杂度留给 V2/V3。
   （风险 R1 关闭）

### 7.3 LOD 金字塔

| 级别 | 尺寸 | 何时用 |
|---|---|---|
| `full` | 成片原像素 | zoom ≥ 1.0 |
| `h1` | 1/2 | 0.5 ≤ zoom < 1.0 |
| `h2` | 1/4 | 0.25 ≤ zoom < 0.5 |
| `h3` | 1/8 | zoom < 0.25（含"适应窗口"的常见档） |

选择规则：取**仍大于等于视口所需像素**的最小一级（否则会放大导致模糊/摩尔纹）。
生成时机：解码后在工作线程一次生成到 `h2`，`h3`/`h1` 按需（翻页后空闲时补）。
`image::imageops::resize(..., FilterType::Lanczos3)`，1/2 与 1/4 用 `CatmullRom`（更快且够）。

### 7.4 元素绘制顺序

```text
1. 底色（棋盘格，PNG 透明区域可见；可关）
2. 图像（LOD + cr.scale）
3. 标注（按数组序；画在成片坐标里）
4. 交互层（选中框、手柄、裁切遮罩、网格线、标注预览）
```

第 4 层**只在屏幕上画**，导出不画 —— 靠 `View::interactive: bool` 区分。

## 8. 标注引擎

### 8.1 Mark 类型

```rust
pub enum Mark {
    Arrow { from: P, to: P, width: f32, color: Color },
    Line  { from: P, to: P, width: f32, color: Color },
    Rect  { rect: Rect, width: f32, color: Color, fill: Option<Color> },
    Ellipse { rect: Rect, width: f32, color: Color, fill: Option<Color> },
    Badge { at: P, radius: f32, text: String, bg: Color, fg: Color }, // 序号 ①②③
    Text  { at: P, text: String, size: f32, color: Color, bg: Option<Color> },
    Pen   { points: Vec<P>, width: f32, color: Color },               // 自由笔
    Highlight { points: Vec<P>, width: f32, color: Color },           // 荧光笔（半透明、圆头）
    Redact { rect: Rect, style: RedactStyle },                        // Mosaic{block} | Blur{radius}
}
```

**尺寸单位一律是成片像素**（不是屏幕像素），这样导出与屏幕一致；屏幕上
`line_width_view = width * zoom`，且设下限 `max(1.0, …)` 以免缩小后线消失。

### 8.2 命中测试

先算 `Mark::bbox()`（core，纯函数），做矩形快筛，再按类型细化：
线段/箭头用"点到线段距离 < max(width, 8/zoom)"，文字用 pango 布局尺寸（需实测一次后缓存）。
**命中区放宽**：至少在屏幕空间 ≥ 8 px（对抗高 DPI 与细线）。

### 8.3 马赛克/模糊（唯一"看得到像素"的标注）

| 样式 | 实现 | 成本 |
|---|---|---|
| Mosaic | 把源图对应区域按 `block` 像素块取均值，画成纯色块 | 与区域面积成正比，一次算好缓存 |
| Blur | 对源图区域做可分离盒式模糊（3 遍近似 Gaussian），可加像素化 | 同上，缓存 |

缓存键 = `(LOD 级别, rect, 参数)`。**v1 只在导出时按全分辨率重算**，屏幕上用当前 LOD
的近似结果（足够判断效果）。注意这是安全性功能（遮挡敏感信息），
所以导出路径必须**严格用全分辨率 + 落到源图区域的真实像素**，不能拿屏幕缓存凑。

### 8.4 工具条（照 satty/swappy 的产品直觉）

底部悬浮条：`箭头 | 线 | 矩形 | 椭圆 | 序号 | 文字 | 自由笔 | 荧光笔 | 马赛克` +
色板（8 色）+ 粗细（3 档）+ `撤销/重做` + `复制` + `另存`。
选中已有标注后同一位置变成 `颜色/粗细/删除`。Esc = 退出标注模式（不是关窗口）。

## 9. 交互与键位

| 键 | 动作 | 备注 |
|---|---|---|
| `←` `→` / `PageUp` `PageDown` | 上一张 / 下一张 | 与 eog/Loupe 一致 |
| `↑` `↓` | 平移（zoom > fit 时） | 否则留给导航 |
| `+` `-` / 滚轮 | 缩放（锚点 = 光标/中心） | |
| `1` / `2`/`F` / `T` | 100% / 适应窗口 | 双击同样切换这两个 |
| `R` / `Shift+R` | 顺时针 / 逆时针 90° | |
| `H` / `V` | 水平 / 垂直翻转 | |
| `C` | 进入裁切 | 拖动四角/边；`Enter` 提交，`Esc` 取消 |
| `A` | 进入标注 | 工具条出现 |
| `Ctrl+Z` / `Ctrl+Shift+Z` | 撤销 / 重做 | |
| `Ctrl+S` / `Ctrl+Shift+S` | 另存副本 / 另存为… | 默认不覆盖 |
| `Ctrl+C` | 复制到剪贴板（PNG + texture） | 与 Shell 截图同一套 |
| `I` | 信息面板（EXIF） | |
| `F11` | 全屏 | |
| `Space` | 幻灯片开始/暂停 | 间隔可配 |
| `Delete` | 删除选中标注 | 不是删文件（删文件只在 `Ctrl+Delete`，且要确认） |

手势：`GtkGestureZoom`（捏合，锚点=中心）、`GtkGestureDrag`（平移/拖标注/拖裁切）、
`GtkGestureClick`（双击切档）、触摸板双指滚动 = 平移。

## 10. 保存与导出（数据安全是这里的第一需求）

### 10.1 默认行为

| 情况 | 默认 |
|---|---|
| 有改动后 `Ctrl+S` | **另存副本** `<名>-标注.<ext>`（satty/Snipaste/Preview 的同款直觉），**绝不覆盖原图** |
| 目标已存在 | 自动 `-2`、`-3` …（不弹窗打断），弹 toast"已存为 …" |
| `Ctrl+Shift+S` | 另存为对话框（可显式选择覆盖，覆盖要二次确认） |
| 无改动时 `Ctrl+S` | 什么都不做，toast"没有改动" |

### 10.2 格式默认

| 源格式 | 默认导出 | 理由 |
|---|---|---|
| JPEG | JPEG（q = 90） | 保持体积与习惯；有标注时也够清晰 |
| PNG / GIF / WebP / TIFF | PNG | 无损，保住透明 |
| 无源（截图/剪贴板） | PNG | |

质量可配（`export.jpeg_quality`，默认 90；>95 时提示"体积会翻倍"）。

### 10.3 明确不做：无损 JPEG 变换

Preview / `jpegtran` 能"无损旋转 JPEG"。v1 **不做**，原因：需要保留并重写全部
APPn 段（EXIF 方向、缩略图、色彩配置）+ 8×8 DCT 块重排，属于"必须严格的元数据手术"，
做不对会毁图。v1 统一"重编码 q90"，并在另存对话框里说明"JPEG 会重新编码"。
（记入 §15，V6 之后作为独立议题。）

### 10.4 元数据策略

| 项 | v1 |
|---|---|
| EXIF orientation | 读取并**烧进像素**（`Frame.d4`），导出时**清除**该标签（否则看第二次又被转一次 —— 最经典的 bug） |
| 其他 EXIF | **不写回**（v1 丢弃），信息面板只展示源文件的 |
| ICC 色彩配置 | 不处理（假设 sRGB），见 §14 R5 |
| XMP / IPTC | 不处理 |

### 10.5 原子写

`写 <目标>.part → fsync → rename`（参考 `mojia-files-core/src/ops/guard.rs` 的思路），
失败时删 `.part`，任何情况下不产生半张图。

## 11. 性能目标（有实测锚点）

| 指标 | 目标 | 实测（V0 已测，见 §18） |
|---|---|---|
| 24MP JPEG 首帧 | < 500 ms | **317 ms**（`image` 解码 6000×4000）；gdk-pixbuf 同一张 157 ms |
| 翻页（相邻已预载） | < 80 ms | **实测 0 ms**：命中预载预览直接显示，全分辨率在后台补齐（§19.3） |
| 缩放/平移 | 60 Hz 不掉帧 | p99 < 8 ms；**实测 5 档缩放 p99 1.5–2.0 ms**（§19.2） |
| 拖动标注 | p99 < 8 ms | 只重绘视口 + 标注层 |
| 内存 | ≤ 512 MB 图像预算 | 超预算降级 LOD（§7.3） |
| 目录 200 张翻页 | 无泄漏、无累积 | 每次切图释放上一个 `LodSet`（`Rc` + 弱引用缓存上一张） |

## 12. 桌面集成

| 集成点 | 做法 | 现状 |
|---|---|---|
| 默认看图应用 | `.desktop` 带 `MimeType=image/png;image/jpeg;…`，`Exec=mojia-viewer %U` | `mojia-files` 用 `gio::AppInfo::launch_default_for_uri` 打开文件（`integration.rs:16`），装上就自动生效 |
| 单实例 + 接收文件 | `GtkApplication` 的 `application_id` + `open` 信号 | 与 terminal 同套路 |
| 从文件管理器拖入 | 接受 `text/uri-list`，也接受 `GdkTexture`（浏览器拖图） | |
| 从 Shell 截图衔入 | `<Print>` 截完的覆盖层加"标注"按钮 → `mojia-viewer --annotate <刚存的png>` | `mojia-shell/src/screenshot.rs` 已经在存 PNG + 剪贴板，只需加一个按钮 + 调用 |
| 设为壁纸 | 调 Shell 控制面（`client.rs` 的 unix socket JSON）设置壁纸路径；无 Shell 时降级为"另存到 `~/图片/壁纸/`" | Shell 目前还没有"壁纸"这个控制面命令 —— 需要先补（V5 的依赖项，见 §13 V5 备注） |
| 剪贴板互认 | `set_texture()` + `text/uri-list` + PNG 字节三件套 | 复制路径与 eog/GIMP 互通 |

> 注意：**没有 mojia 合成器时全部功能仍然可用**（除"设为壁纸"的直连路径），
> 这与 `docs/19`/`docs/20` 的可移植性口径一致。

## 13. 里程碑（每个都是可运行、可验证的垂直切片）

> **V0–V4 已完成**（`cargo run -p mojia-viewer <图>`），落地记录见
> §18（V0）、§19（V1）、§20（V2）、§21（V3）、§22（V4）。

| 阶段 | 内容 | 验收 |
|---|---|---|
| **V0** 骨架 | `cargo run -p mojia-viewer <file>`：窗口 + headerbar + `image` 解码 + fit 显示 + 上下张 + 拖放 + 单实例；`mojia-image-core` 的 `geom`/`decode`/`save` 三个模块带单测 | 在 GNOME Wayland / X11 / Xvfb 都能起；打开 24MP JPEG 首帧 < 500 ms |
| **V1** 缩放与性能 | LOD 金字塔、滚轮/捏合/双击缩放、平移、全屏、胶片条、相邻帧预载、**§7.2 的两个点实测** | 缩放平移 60 Hz；`tracing` 打点记录每帧 paint 耗时 |
| **V2** 几何非破坏 | `Frame`（D4 + 裁切）+ 撤销栈、旋转/翻转/裁切交互（手柄 + 遮罩 + 九宫格）、`remap_marks` | §6.2 五条不变量全部有单测；`旋转→裁切→旋转` 的对照测试与 GIMP/ImageMagick 结果一致 |
| **V3** 标注基础 | 箭头/线/矩形/椭圆/序号/文字/自由笔 + 选中/拖动/改色/改粗细/删除 + 撤销合并 | 拖动 60 Hz；导出与屏幕逐像素比对（容差 0） |
| **V4** 遮挡与出口 | 马赛克/模糊/荧光笔；复制到剪贴板；另存副本（PNG/JPEG/WebP）与原子写 | 马赛克导出后**原始像素不可恢复**（单测：把导出图做 OCR/直方图对比） |
| **V5** 集成 | 桌面 MIME、`--annotate`（Shell 截图按钮）、设为壁纸（含 Shell 控制面补充）、AVIF 导出、信息面板 | 从 `mojia-files` 双击图片→查看→标注→另存→在文件管理器看到副本 |
| **V6** 打磨 | 动图（GIF/WebP 播放）、幻灯片、配置项、键位自定义、缩略图条样式、无障碍（`GtkAccessible` 角色/标签） | 键位表 100% 可配置且默认值有文档；键盘能完成全流程 |

**V0 先做的四件"验证型"实验**（照 `docs/20` F0 的做法，避免后面返工）：

1. `Snapshot::append_cairo(bounds)` 的 bounds 是否就是栅格化区域（用 30000 px 宽的假图验证不会 OOM）；
2. 平移时每帧 CPU 成本（2560×1600 视口）—— 决定要不要上"整帧 texture 平移"优化；
3. `image` vs gdk-pixbuf 对同一张 AVIF/JPEG 的归一化像素差异（容差多少）；
4. cairo 预乘 ARGB32 与 `GdkMemoryTexture(R8g8b8a8)` 的往返是否保真（半透明 PNG 测试图）。

## 14. 风险登记

| # | 风险 | 影响 | 缓解 |
|---|---|---|---|
| R1 | `append_cairo` 每帧 CPU 栅格化，平移时掉帧 | 体验 | **已关闭**（§19.2）：LOD + `Bilinear` 后 p99 = 1.5–2.0 ms（预算 8 ms）。真到 4K 视口再考虑"缓存整帧 texture + `GskTransform`" |
| R2 | 大图内存爆炸（100MP 全 LOD = 523 MB） | 进程被杀 | `image_budget` + LOD 降级 + `image::Limits` 限制解码上限（默认 200MP，可在配置放开） |
| R3 | 两个解码器归一化不一致（alpha/EXIF/色彩） | 偶发"这张图颜色不对" | 只有一个归一化出口（D4）；**黄金图对比测试**：阈值按实测定 —— JPEG 最大差 **3**、PNG 最大差 **1**（§18 ③），所以阈值给 4/2 而不是拍脑袋的 0 |
| R4 | 标注在裁切/旋转后错位 | 数据错误感 | **已关闭**：几何见 §20.3（逐像素）；标注见 §21.2（重映射单测 + 自检里"旋转后标注位置变了但还在"） |
| R5 | 无颜色管理：广色域显示器/AdobeRGB 图偏色 | 观感 | v1 明确写进"不做"，信息面板显示"未做色彩管理"；v2 评估 `lcms2`（系统已有 `liblcms2.so.2`） |
| R6 | 误覆盖原图 | 数据丢失 | **已落地**（§22.3）：默认另存副本、冲突自动加序号、原子写；自检断言"原图没被动过" |
| R7 | 恶意图片（解码器漏洞） | 安全 | v1：工作线程 + `Limits`；v2：评估 `glycin`（沙箱解码，apt 有 `glycin-loaders 1.0.1`） |
| R8 | 文字标注的字体在不同机器不一致 | 导出差异 | 只存 font family + size，fontconfig 匹配最接近字体；信息面板提示"字体可能被替换"；不内嵌字体 |
| R9 | 动图/多帧格式的行为含糊 | 期望落差 | v1 明确"只显示首帧 + 状态栏标注 `GIF（动图，v1 显示首帧）`"，V6 再做播放 |

## 15. 明确不做（v1）

图层、选区、蒙版、画笔引擎、曲线/色阶/白平衡、污点修复、RAW 解码、JPEG XL、
颜色管理（ICC）、无损 JPEG 变换、EXIF 写回、批处理 CLI、插件系统、PDF/EPS 导入、
打印、人脸/物体识别、云同步。

每一条都对应一个"将来可以独立立项"的边界，**不是"以后再说"的模糊地带**。

## 16. 与仓库其它部分的关系

```text
mojia-files ──(默认应用/MIME)──► mojia-viewer
mojia-shell ──(截图后"标注"按钮)──► mojia-viewer --annotate
mojia-shell ◄──(设为壁纸)── mojia-viewer            # Shell 侧需补一个控制面命令
mojia-image-core ──可被──► mojia-web（<img> 查看/另存）、mojia-settings（壁纸预览）复用
```

三条可以立刻兑现的复利：

1. **标注引擎是通用的**：截图标注、文件管理器预览上的"标一下"、甚至将来
   `mojia-capture-test` 的可视化，都用 `mojia-image-core` 的 `Mark` + `paint()`；
2. **LOD + 归一化出口是通用的**：Shell 的壁纸要按每个输出（per-output scale）生成不同
   尺寸，正好是同一套 LOD 逻辑；
3. **"另存副本 + 原子写 + 不覆盖"的纪律**已经在 `mojia-files-core` 里立过一遍
   （`ops/guard.rs`），这里直接沿用同一套实现思路，不重新发明。

## 17. 一句话总结

**这不是一个"小 Paint"，而是"看图 + 非破坏变换 + 矢量标注 + 另存副本"。**
全部复杂度集中在两个地方：`Frame`（D4 + 裁切的规范化，几十行 core 逻辑）和
`paint()`（唯一一条 cairo 渲染路径）。其余都是 GTK 与系统已有的能力。
所以它比文件管理器/浏览器**小一个量级**，但把 `docs/19`–`docs/22` 的工程纪律照抄。

## 18. V0 落地记录（可跑、可测）

```bash
cargo run -p mojia-viewer -- 图片或目录      # 看图：适应窗口 + 上一张/下一张 + 拖放 + 单实例
cargo test -p mojia-image-core -p mojia-viewer  # 40 个单测（D4/像素/解码/导航/导出/预乘）
sh scripts/viewer-check.sh                    # 端到端自检（无人工，见 §18.3）
sh scripts/viewer-check.sh all                # 再加 §13 的三个验证型实验
```

### 18.1 落地的模块（与 §5 的差异）

| 模块 | 计划 | 实际 | 说明 |
|---|---|---|---|
| `mojia-image-core::geom` | D4 + 裁切 | **只有 D4** | `Frame`/`RectI` 是 V2 的活，V0 用不到就不写（不留空壳） |
| `mojia-image-core::raster` | 未在 §5 列出 | **新增** | 解码器的唯一出口形状（RGBA8 非预乘）+ 定向/缩放，比让 UI 层碰 `image` 类型更干净 |
| `mojia-image-core::nav` | 未在 §5 列出 | **新增** | 同目录列表 + 自然序，是 `←`/`→` 的数据来源，纯逻辑可测 |
| `mojia-viewer::canvas` | 自绘 `GtkWidget` | **`GtkDrawingArea`** | `draw_func` 拿到的就是 `append_cairo(bounds = 控件分配区)` 的上下文，**栅格化天然被限制在视口内**（§18.2 ① 已证实）；V1 要"缓存整帧 texture + 变换"时再换自绘 |

新增依赖全部落在计划内：`image 0.25`（无 AVIF 编码）、`kamadak-exif 0.6`。`gtk::cairo` / `gtk::gdk_pixbuf` 由 gtk4 re-export，没有额外声明。

### 18.2 四个验证型实验的结论（本机：X11 + mutter，3840×2160）

跑法：`sh scripts/viewer-check.sh all`（或 `mojia-viewer --experiment bounds|pan|premul|decode-diff:<file>`）。
实验用**独立的 app id**（`org.mojia.Viewer.Experiment`）—— 不然 GApplication 的单实例会把实验进程
转发给正在运行的查看器，现象是"跑了什么都没输出"（这个坑真踩了一次，见 §18.4）。

**① `append_cairo(bounds)` 的 bounds 就是栅格化区域**（同一份绘制，只改 bounds）：

| bounds | 首帧 | 纹理 |
|---|---|---|
| 800×600 | 21.8 ms | 800×600 |
| 2000×1500 | 49.3 ms | 2000×1500 |
| 4000×3000 | 118.1 ms | 4000×3000 |

**结论**：耗时随面积线性增长 → `bounds` 必须是可见矩形（大图放大到 400% 才不会尝试分配巨纹理）。
`GtkDrawingArea` 自动满足这一点，所以 V0 用它；换成自绘 `GtkWidget` 时这条纪律要自己守。

**② 平移成本：LOD 是必需项，不是优化项**（800×600 视口，cairo 缩小采样，60 帧）：

| 源尺寸 | 滤镜 | 平均 | p99 |
|---|---|---|---|
| 4096×3072（5× 缩小） | Good | **42.42 ms** | 56.81 ms |
| 4096×3072（5× 缩小） | Nearest | 1.14 ms | 1.68 ms |
| 1024×768（LOD 1/4，1.28×） | Good | **0.81 ms** | 1.17 ms |
| 800×600（LOD 1/5，1:1） | Good | **0.27 ms** | 0.69 ms |

**结论**：大比例缩小时 cairo 的 `Good` 滤镜贵 40 倍（42 ms → 24 fps）；换成"接近 1:1 的 LOD"后
降到 1 ms 以内。所以 §7.3 的 LOD 金字塔与"按视口选 LOD"是**先决条件**，V1 不做就没法平移。
V0 的临时对策正是按长边 4096 预缩一次（`canvas.rs::PREVIEW_LONG_EDGE`），它同时也把 24MP 图
的内存从 96 MB 压到约 44 MB。

**③ 两条解码路径的差异**（`image` vs `gdk-pixbuf`，抽样每 7 个像素）：

| 样本 | 解码 | 最大差 | 平均差 | 耗时 |
|---|---|---|---|---|
| 6000×4000 JPEG | 328 ms / 157 ms | **3** | 0.011 | image 慢一倍 |
| 800×600 PNG（带 alpha） | 7 ms / 15 ms | **1** | 0.142 | image 快一倍 |

**结论**：差异来自 JPEG 的色度上采样，量级 ≤ 3；所以 §14 R3 的黄金图阈值定为 4（JPEG）/ 2（PNG），
不能定成 0。顺带得到：gdk-pixbuf 解码更快，但**不读 EXIF 朝向** —— 朝向只能由我们补。

EXIF 朝向这条链路也真验过了（ImageMagick 写不出 JPEG 的 orientation，用 TIFF 代替）：

```text
$ convert base.png -orient RightTop exif6.tif        # 800×600，Orientation=6
$ mojia-viewer --experiment decode-diff:exif6.tif
  尺寸：image 600×800 / gdk-pixbuf 800×600（gdk-pixbuf 不读 EXIF 朝向）
```

也就是说 `probe → D4::from_exif → Raster::oriented` 这条链是通的，而且和"不读朝向"的对照组
正好差 90°，这正是 §10.4 要求的"把朝向烧进像素、导出时清掉标签"。

**④ 预乘 / 字节序**：cairo `ARgb32` ✓；`Texture::download()` **✓ 且与 cairo 字节完全一致**；
`TextureDownloader::download_bytes()` 默认也是 ARGB32 预乘，**显式 `set_format(R8g8b8a8)`** 才给
非预乘 RGBA。
**结论**：cairo ↔ `GdkTexture` 可以零转换搬运（`surface::premultiplied_bgra()` 是唯一的一次转换点），
只有"再编码 PNG"时才需要反向预除。

### 18.3 端到端自检（`scripts/viewer-check.sh`）

按键注入要跟窗口管理器打架（本项目在 mutter 下试过 XTest：焦点抢不过别的窗口），
所以翻页链路改成**自检**：造 3 张尺寸不同的样品 → 打开 → 翻页 → 断言标题/页码/按钮状态 →
把画布 dump 成 PPM 并**断言"画布上真的有像素"**（非背景像素占比 > 2%）。

```
端到端自检（翻页 / 解码 / 绘制）
  [✓] 第一张：标题 / 页码 / 状态栏（900×600 · PNG）/ 「上一张」禁用
  [✓] 画布 1 上真的有图（非背景像素 64.2%）
  [✓] 第二张：标题 / 页码 / 画布 2（57.2%）
  [✓] 第三张：自然序（a-10）/ 页码 / 「下一张」禁用 / 状态栏报出 JPEG / 画布 3（37.1%）
  [✓] 最后一张之后翻页要停住 / 往回翻两张
  [✓] 打不开的路径要给可读错误 / 没有可翻的邻居（两个按钮都禁用）
结果：全部通过
```

其中"画布上真的有图"这一条不是形式主义 —— 它逮住了 §18.4 的第 1 个 bug。

### 18.4 V0 踩过的三个坑（都会在 V1 复现，记下来）

1. **`Rc<Window>` 提前释放**：`Window` 里只放 `WeakRef`/`Weak`（防循环引用），但 `connect_open`
   里创建的 `Rc<Window>` 一返回就掉了 —— 于是解码结果回到主循环时 `weak.upgrade()` 全是 `None`，
   **窗口在、图永远不出现**（现象是最难查的那种：日志里"解码完成"有，屏上全黑）。
   解法：`main` 用一个 `Rc<RefCell<Option<Rc<Window>>>>` 持有它，`close_request` 时清空。
   （这也是 `mojia-files` 用"控件持 `Rc<Window>`"解决同一问题的另一种写法。）
2. **`g_application_run` 把 `argv[0]` 当程序名丢掉**：`run_with_args(&files)` 会静默吞掉第一个文件，
   变成"没有参数" → 界面显示空状态。必须自己补一个 `"mojia-viewer"` 放最前面。
3. **实验进程被单实例转发**：`--experiment` 时若已有查看器在跑，新进程直接把请求转给它并退出，
   实验什么都不跑也没有输出。实验改用独立 app id。

### 18.5 V0 没做的（按计划留给后续）

缩放/平移（V1）、旋转/翻转/裁切与撤销（V2）、标注（V3）、马赛克与剪贴板（V4）、
导出 UI、信息面板、动图、AVIF/HEIF/SVG 兜底解码、`--annotate` 的真实含义、桌面 MIME 与壁纸集成。

## 19. V1 落地记录：缩放 / 平移 / LOD / 胶片条 / 预载

```bash
cargo run -p mojia-viewer -- 图片或目录      # 滚轮/捏合缩放，拖动平移，底部胶片条
sh scripts/viewer-check.sh                  # 31 项端到端自检（含缩放/LOD/胶片条/预载）
sh scripts/viewer-check.sh perf             # V1 验收：各档缩放下一帧多少毫秒
sh scripts/viewer-check.sh all              # 自检 + 全部验证型实验
```

用法补充：滚轮/双指捏合/`+`/`-` 缩放（**锚点是光标**），`1` = 100%，`2`/`f`/`t` = 适应窗口，
双击画面切换这两档，拖动=平移，`↑`/`↓` 微调，`F11` 全屏，`Esc` 退全屏。

### 19.1 落地的模块（与 §5 的差异）

| 模块 | 计划 | 实际 | 说明 |
|---|---|---|---|
| `core::view` | 未在 §5 列出 | **新增** | 缩放档位（Fit/Actual/Custom）+ 平移 + `to_image/to_view`。缩放不产生像素，只产生一个仿射变换，所以能整块抽出来单测（13 个测试，含"锚点不动""夹紧"两条不变式） |
| `core::lod` | `viewer/lods.rs` | **挪进 core** | 选级是纯数学（`plan`/`needed_px`/`pick`），放 core 才能单测；真正的缩放与像素搬运留在 `viewer/artwork.rs` |
| `viewer/artwork.rs` | `viewer/lods.rs` | **改名** | 工作面在"把 `Raster` 变成**可以零拷贝交给 cairo** 的字节"：预乘 + 字节序转换在 worker 里做完，主线程只 `create_for_data`（零拷贝） |
| `viewer/canvas.rs` | 自绘 `GtkWidget` | **仍是 `GtkDrawingArea`** | 见 §19.2：实测一帧 1.5–2 ms，不需要"缓存整帧 texture"那把重锤 |
| `viewer/filmstrip.rs` | 胶片条 | 新增 | 超过 400 张时只渲染当前附近的窗口（不做虚拟化，用滑动窗口绕开） |
| `viewer/loader.rs` | 单线程 + 合并 | **两条线程** | `open`（用户正在看的）与 `background`（预载 + 缩略图）分开：预载绝不能挡住按 `→` |

### 19.2 验收实验：`canvas-perf` 与 `cairo-filter`

**`canvas-perf`**（6000×4000 源，1100×700 视口，每帧都换平移，20 帧取 p50/p99）：

| 档位 | 选中的 LOD | 该级长边 | p50 | p99 |
|---|---|---|---|---|
| 适应窗口 | 2 | 1500 | 1.52 ms | 1.95 ms |
| 50% | 1 | 3000 | 1.26 ms | 1.54 ms |
| 100% | 0 | 6000 | 1.42 ms | 1.59 ms |
| 200% | 0 | 6000 | 1.46 ms | 2.03 ms |
| 400% | 0 | 6000 | 1.45 ms | 1.83 ms |

**最差 p99 = 2.03 ms（预算 8 ms）→ 60 Hz 有余量**，V1 的验收指标达成。
LOD 选级也验了：适应窗口用降采样级（1500），100% 及以上用原分辨率（6000）——
"放大到 400% 也只要原分辨率，不会凭空变清晰"。

**第一次跑这个实验时"适应窗口"是 17.7 ms**，隔离后找到原因，这是本轮最有价值的一条实测：

| 倍率 | `Bilinear` | `Good` |
|---|---|---|
| 0.3 | 0.84 ms | **10.12 ms** |
| 0.5 | 1.24 ms | 1.64 ms |
| 0.6 | 2.01 ms | **19.28 ms** |
| 0.7 | 1.65 ms | **19.53 ms** |
| 0.8 | 1.52 ms | 1.49 ms |
| 0.9 | 1.73 ms | 1.53 ms |

**cairo 的 `Filter::Good` 不是"越缩小越慢"，而是有病理倍率**（0.3/0.6/0.7 要 10–20 ms，
0.5/0.8/0.9 只要 1.5 ms；同一个 0.7 在早先的 `pan` 实验里也是 42 ms 量级）。
所以画布的采样规则定为：**1:1 用 `Nearest`，其余用 `Bilinear`**；更高质量靠 LOD 保证
（选级后残留倍率 ≤ 2，双线性足够）。省下来的不是几毫秒，是"看得见的拖动卡顿"。

**结论：V1 不做"缓存整帧 texture + `GskTransform`"**（§7.2 的优化项）—— 数据不支持它。

### 19.3 相邻预载："先清晰度、后分辨率"

| 决策 | 做法 | 理由 |
|---|---|---|
| 预载什么 | 只预载**小尺寸预览**（长边 2048，24MP 源约 11 MB），前后各一张 | 全套 LOD 121 MB 存不起两份；而"翻页后立刻有东西可看"只需要 1 屏像素 |
| 翻页流程 | 命中预载 → **立刻显示预览**（0 ms）→ 后台请求全分辨率 → 到了就**原地升级**（视图不重置） | 用户感觉是"瞬间出现，然后变锐"；比转圈等一次全解码好得多 |
| 代价 | 一页会被解码两次（预载一次 + 全分辨率一次） | 明知的取舍：多花 CPU 换零等待。要省 CPU 就得存两份全套 LOD（+121 MB），不值 |
| 内存 | 当前图 121.6 MB（LOD 全套）+ 预载 11 MB + GTK 基线；24MP 实测 **362 MB** | 在 §4.2 的 512 MB 预算内 |

### 19.4 自检（31 项，`scripts/viewer-check.sh`）

在 V0 的 17 项之外，V1 补了这些**能抓住回归**的断言：

```
[✓] 1 = 100% / 2 = 适应窗口 / 嵌进一档后状态栏报百分比
[✓] 100% 时选原分辨率（LOD 0）
[✓] LOD 级数 > 1（有降采样级可用）
[✓] 适应窗口时选降采样级（> 0）
[✓] 一帧的绘制耗时在预算内（实测 2.89 ms < 8）
[✓] 胶片条可见 / 项数 3 / 高亮当前项 / 缩略图已经画上去
[✓] 相邻图预载已就绪 / 预载命中后仍然换了图 / 胶片条高亮跟着换
```

两个坑（都跟"时机"有关，值得写下来）：

1. **自检不能按固定节拍断言**：第一张样品换成 3000×2000 之后，400 ms 时解码+LOD 还没完成，
   状态栏还停在路径上。改成"这一步要图就绪就等下一拍"（`NEEDS_IMAGE` 门）。
2. **头一帧含"首次触碰像素"的页错误**：100% 那一帧第一次画 24 MB 的 LOD，实测 17–18 ms；
   稳态的第二帧才 1.4 ms。所以"性能断言"必须量**第二帧**，不然会误判成"要不要上重优化"。

### 19.5 V1 没做的

旋转/翻转/裁切与撤销（V2）、标注（V3）、马赛克与剪贴板（V4）、导出 UI（V4）、
信息面板与动图（V6）、AVIF/HEIF/SVG 兜底解码与桌面集成（V5）、
胶片条虚拟化（现在超过 400 张只渲染邻近窗口）、缩放手势的惯性/动量。

## 20. V2 落地记录：非破坏几何 + 撤销

```bash
cargo run -p mojia-viewer -- 图片         # R / Shift+R 旋转，H / V 翻转，C 裁切，Ctrl+Z / Ctrl+Shift+Z
sh scripts/viewer-check.sh               # 43 项端到端自检（含几何/撤销/重做）
sh scripts/viewer-check.sh all           # 再加 frame-render：画布像素 vs 落像素，逐像素比对
```

### 20.1 落地的模块

| 模块 | 内容 | 单测 |
|---|---|---|
| `core::frame` | `RectI` + `Frame{d4, crop}` + `remap_rect` + `materialize` | 9 个（含两个"对照原始像素"的测试） |
| `core::doc` | `Document`（源文件 + 几何 + 撤销栈）+ `Edit` 五种动作 | 6 个 |
| `core::undo` | 快照式 `UndoStack<T>`（上限 200） | 4 个 |
| `core::geom`（扩） | `forward_matrix` / `inverse_matrix`：D4 → 仿射矩阵 | 2 个（与 `map_unit` 逐点对账） |
| `core::raster`（扩） | `Raster::cropped` | 2 个 |
| `viewer::canvas`（改） | 把 `d4 + crop` 当仿射变换交给 cairo；裁切模式（遮罩/九宫格/8 手柄/拖动） | — |

**关键点：几何编辑不搬像素。** 旋转/翻转/裁切在屏幕上只是给 cairo 多了三个矩阵
（`translate(-crop)` → D4 矩阵 → 缩放），所以撤销/旋转都是"立刻"的；
唯一真的搬像素的地方是 `Frame::materialize`（V4 导出用），两者由 `frame-render` 实验逐像素对账。

### 20.2 验收：`frame-render`（画布像素 vs `materialize`）

| 用例 | 结果 |
|---|---|
| 原样 / 水平翻转 / 垂直翻转 / 裁切 | ✅ 逐像素一致 |
| 顺时针 90° / 逆时针 90° / 裁切后旋转 | ✅ 逐像素一致 |

这个实验**抓到了一个真 bug**：绘制时把 D4 矩阵写成了逆矩阵。翻转和裁切看不出来
（翻转矩阵自逆、裁切的 D4 是单位元），只有旋转错 —— 而"尺寸断言"完全发现不了它
（尺寸对、内容转了反方向）。这正是"同一份逻辑要有两条独立路径互相校验"的价值。

### 20.3 "旋转 → 裁切 → 再旋转"的对照测试

`frame::tests::rotate_crop_rotate_matches_an_oracle`：同一个 `Frame` 操作的序列，
一边用 `Frame` 记账后 `materialize`，另一边逐像素老老实实 `oriented → cropped → oriented`，
两边必须**逐像素相等**。这就是 §6.1 说的"顺序回放会切错地方"的回归测试。

另外 `flip_and_rotate_compose_like_pixels` 覆盖了四种组合（翻转后转 / 转后翻转 / 逆时针 / 转置），
每一对都与逐像素结果比对 —— 顺序不能靠猜，只能靠对账。

### 20.4 不变量覆盖（对应 §6.2）

| # | 不变量 | 现在由谁保证 |
|---|---|---|
| 1 | 成片尺寸 == 裁切尺寸 | `size_is_always_the_crop_size`（裁切前后 × 8 个 D4 全覆盖） |
| 4 | 撤销/重做逐字段恢复 | `undo_redo_restores_the_frame_exactly` + 自检里"三步编辑→撤销三次→尺寸回原样" |
| 5 | 渲染尺寸 == `frame.size` | `frame-render` 用 target 尺寸 = `frame.size` 画，再逐像素比 |
| 2/3 | 标注的重映射与 z 序 | 原语 `remap_rect` 已测；`Mark` 本体留 V3 |

### 20.5 自检新增（43 项，节选）

```
[✓] 顺时针旋转后成片尺寸 (600, 800)   [✓] base 像素尺寸不受几何影响 (800, 600)
[✓] 画布按成片尺寸做视图数学          [✓] 状态栏跟着报新尺寸
[✓] 水平翻转不改变尺寸                [✓] 裁切模式里状态栏变成操作提示
[✓] 裁切后成片尺寸 (300, 400)         [✓] 状态栏标出已裁切
[✓] 三步编辑都进了撤销栈 (3, 0)        [✓] 撤销三次回到原尺寸 (800, 600)
[✓] 撤销到底之后没有改动              [✓] 撤销栈翻转成可重做 (0, 3)
[✓] 重做一步 (600, 800)
```

又一次踩到同一个形状的坑：**`set_frame` 会触发 `refresh_status`，而它又要借 `doc`** ——
在 `doc.borrow_mut()` 里调 `set_frame` 直接 `RefCell already mutably borrowed` panic。
规矩写下来：**改完状态先放借用，再通知界面**。

### 20.6 V2 没做的

标注（V3）、裁切时的键盘微调（方向键移 1px）与宽高比锁定、拉直（±角度，V5 可选）、
导出 UI（V4，`materialize` 已就位）、裁切后的字节预算检查（现在是"能显示就显示"）。

## 21. V3 落地记录：标注引擎

```bash
cargo run -p mojia-viewer -- --annotate 图片   # 直接进标注模式
# 或者打开后按 A
sh scripts/viewer-check.sh               # 57 项端到端自检（含标注的增删改与随几何重映射）
sh scripts/viewer-check.sh all           # 再加 marks-render：画出来的像素 ⊆ 它自己的 bbox
```

工具条：`选择 / 直线 / 箭头 / 矩形 / 椭圆 / 序号 / 文字 / 画笔` + 8 色板 + 三档粗细 + 完成。
选择工具下拖动可挪标注、`Delete` 删除、`Esc` 退回选择（再按一次退出标注模式）。

### 21.1 落地的模块

| 模块 | 内容 | 单测 |
|---|---|---|
| `core::mark` | `Point` / `RectF` / `Color` / `MarkBody`（线、箭头、矩形、椭圆、序号、文字、自由笔）/ `Mark` | 12 个（bbox、命中、平移、变换、颜色粗细） |
| `core::doc`（扩） | 标注增删改 + 拖动合并 + **标注随几何重映射** | 6 个 |
| `viewer::canvas`（扩） | 画标注、命中、拖动、草稿、选中框 | — |
| `viewer::markbar` | 工具/颜色/粗细浮条（`ToggleButton` 分组 + CSS 色板） | — |
| `viewer::window`（扩） | 标注模式、文字输入 popover、`A`/`Delete`/`Esc`、状态栏提示 | — |

**标注是矢量的**（不画进像素）：所以改色/改粗细/删除/撤销都只改几十字节，
缩放旋转时跟着走，导出时才按目标分辨率重新光栅化（V4）。

### 21.2 坐标不变量：标注永远活在成片空间

几何一变（旋转/翻转/裁切），`Document` 按 D4 把每个标注点重映射一遍：

| 情况 | 处理 | 单测 |
|---|---|---|
| 旋转/翻转 | 每个点过 `d4.map_unit`（连同裁切偏移一起换算） | `marks_follow_the_geometry`：100×80 上 (10,10) 顺转后必须落在 (70,10)，转回来必须复原 |
| 裁切 | 平移 −selection 原点；**完全在框外的丢掉**，压线的留下 | `crop_translates_and_drops_marks` |
| 矩形类 | 两个对角点重映射后重新归一化（D4 下仍是轴对齐矩形） | `box_marks_stay_axis_aligned_after_rotation` |

于是"先画后裁"和"先裁后画"得到同一张图 —— 这是 §6.2 第 2 条的直接后果。

### 21.3 验收实验 `marks-render`：画出来的像素 ⊆ bbox

命中测试、选中框、裁切丢弃全靠 `Mark::bbox()`。所以这条实验用**纯黑底图 + 七种亮色标注**，
按 1:1 画一遍，逐像素检查"所有非黑像素都落在某个标注的 bbox 内（放宽 2px 抗锯齿）"。

**第一次跑就抓到 562 个像素在框外**，两个原因：

1. **文字 bbox 估小了**：原来一刀切按 `0.62 em/字` 估，对 CJK 只有实际宽度的一半 →
   "点不中文字"、选中框框不住。改成逐字符估（ASCII 0.55 em、CJK 1.0 em）后归零。
2. 选中虚线框是 **UI 叠加层**（故意画在 bbox 外一点），不应该算进标注 —— 比对前先取消选中。

这条实验现在守的是"模型与绘制一致"，和 `frame-render` 守"显示与导出一致"是同一个思路：
**同一份数据的两条路径必须能互相校验**。

### 21.4 拖动合并（§6.3 的"一次拖动一步撤销"）

`Document::begin_marks()` 记下"变更前"的快照，拖动期间的所有 `update_mark` 都不再入栈，
`end_marks()` 时**只有真的变了**才提交一步（没变就丢掉）。单测：

- `dragging_marks_merges_into_one_undo_step`：20 次更新 → 撤销栈只 +1；
- `empty_drag_leaves_no_undo_step`：拖了但没动 → 不留空步。

### 21.5 自检新增（57 项，节选）

```
[✓] 进入标注模式（工具条出现）        [✓] 三个标注都加上了 (3)
[✓] 新加的标注自动选中                [✓] 状态栏报出标注数量
[✓] 改色/改粗细作用在选中项上        [✓] 删除选中标注 (2)
[✓] 撤销把标注加回来 (3)              [✓] 旋转后标注还在且位置变了
[✓] 画布 5-标注后 上真的有图          [✓] 裁切后框外的标注被丢掉
[✓] 退出标注模式（工具条收起）
```

### 21.6 V3 没做的（明确留给后面）

马赛克/模糊/荧光笔（V4，需要读源图区域并缓存）、导出与剪贴板（V4）、
文字用 Pango 做精确度量与字体匹配（现在用 cairo toy API + 逐字符估算，
换 Pango 只影响"多个字重/CJK 混排"的观感，不影响命中判定的正确性，见 §21.3）、
标注的复制/粘贴、图层顺序调整（现在按创建顺序，后画的在上）。

## 22. V4 落地记录：遮挡与出口

```bash
cargo run -p mojia-viewer -- --annotate 图片     # 工具条里选「马赛克 / 模糊 / 荧光笔」
# Ctrl+S 另存副本（不覆盖原图）· Ctrl+Shift+S 另存为 · Ctrl+C 复制到剪贴板
sh scripts/viewer-check.sh all                  # 62 项自检 + 9 个实验
```

### 22.1 落地的模块

| 模块 | 内容 | 单测 |
|---|---|---|
| `core::redact` | 马赛克（块均值）、模糊（两遍盒式≈高斯）、越界/小块处理 | 6 个 |
| `core::mark`（扩） | `Highlight`（半透明折线）、`Redact { rect, style }`、`RedactStyle` | 3 个 |
| `core::decode`（扩） | `load_from_bytes`（导出后自检读回来；将来"粘贴图片"也用） | — |
| `viewer::export` | `render`（图像 + 遮挡 + 标注 → 位图）、`save_copy`、`save_as`、`copy_to_clipboard` | 1 个 |
| `viewer::canvas`（扩） | 荧光笔绘制、遮挡预览（从 **level 0** 取像素跑同一份 core 算法 + 按标注缓存） | — |
| `viewer::window`（扩） | 三个出口动作 + 快捷键 + 状态栏 toast | — |

### 22.2 遮挡是**安全性功能**，所以走同一条像素路径

| 路径 | 做法 |
|---|---|
| 屏幕预览 | 从 **level 0（全分辨率）** 抠出该区域 → `core::redact::apply` → 贴回（按"标注+区域+样式+朝向"缓存，几何一变键就变） |
| 导出 / 复制 | 同上，但直接改导出 surface 的像素 |
| 两者关系 | **同一份 core 代码**，屏幕只是被缩放显示 —— 所以自检能断言"屏幕 == 导出，1:1 逐像素差异 0" |

为什么不用"画个马赛克色块"：那样既不能保证盖住（半透明/抗锯齿会露出下面的内容），
也不可能和导出一致。`--experiment redact-export` 的判据是硬的：

```
遮挡区 130 个块：块内不一致 0 个；残留原始黑白像素 0 个
存成 PNG 再读回：残留原始黑白像素 0 个
与「直接对源像素做马赛克」逐像素比：不同 0 个
对照组（不遮挡）：第 60 行里仍能数出 50 个白像素
[✓] 遮挡不可逆（块内一致、没有原始像素、存盘后也没变），对照组仍有细节
```

这个实验**抓到一个真 bug**：`region_of()` 里把成片坐标平移写成了 `+region`，
于是"抠出来的区域"其实是图的左上角被搬到该位置 —— 屏幕上和导出里都是错的（条纹还在）。
改成 `-region` 之后两个路径同时对，也顺手证明了这条实验的价值：**尺寸对的断言抓不到这种错**。

### 22.3 出口：默认不覆盖，冲突加序号，原子写

| 规则 | 实现 | 自检断言 |
|---|---|---|
| 默认另存副本 | `<名>-标注.<ext>` | 文件名带「-标注」 |
| 冲突自动加序号 | `-标注-2`、`-标注-3`（`core::save::plan_with`） | 再存一次得到 `-标注-2` |
| 原子写 | 写 `.part` → `fsync` → `rename` | 落盘文件存在 |
| **绝不覆盖原图** | 目标名永远不等于源名 | 原图仍存在 |
| 剪贴板 | `gdk::Clipboard::set_texture`（与 GIMP/eog 互通） | 复制成功 |

屏幕与导出的一致性由这条自检守住（1:1、去掉 1px 边框）：

```
[✓] 屏幕 == 导出（1:1 逐像素，120×120，差异 0）
```

### 22.4 自检新增（62 项，节选）

```
[✓] 荧光笔与遮挡都加上了          [✓] 画布 6-遮挡后 上真的有图
[✓] 另存副本文件名带「-标注」      [✓] 第一次另存的文件真的落盘
[✓] 再存一次自动加序号（不覆盖）  [✓] 原图没有被改名/覆盖
[✓] 复制到剪贴板                  [✓] 屏幕 == 导出（1:1 逐像素，差异 0）
```

### 22.5 V4 没做的

荧光笔"压在图下层"的混合模式（现在是叠在上面半透明）、遮挡的羽化/圆角、
导出时的 EXIF/ICC 处理（现在统一丢掉元数据，见 §10.4）、
批量导出与"导出尺寸"选项（`Frame.scale` 已经留了字段）、拖动遮挡时的实时预览
（现在松手才重算，因为要读像素）。
