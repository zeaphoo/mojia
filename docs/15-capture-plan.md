# 下一步：窗口缩略图（截图捕获）—— 方案调研与实施计划

![截图验证](images/m4-screencopy.png)

> **状态**：方案 B（`wlr-screencopy`）**已实现并验证**（截图就是本机实测产物）。
> 下面第 1–3 节是最初的调研记录（保留下来对照"当初怎么判断的"），
> 第 6 节是落地后的实现笔记与新踩的坑。

## 1. 需求

| 场景 | 要什么 |
|---|---|
| Dock 悬停预览 | 某个**窗口**的缩略图（不是整屏截图） |
| Alt-Tab 切换器缩略图 | 同上 |
| 截图工具（grim/Flameshot/portal） | **输出区域**截图 |

前两个只要"窗口纹理"，第三个要"屏幕区域截图"。两者的实现路径不一样。

## 2. 三条可选路径

### A. `ext-image-copy-capture-v1`（标准，GNOME/KDE 都在推）

- **现状**：smithay 0.7 **没有实现**（`src/wayland/` 下没有，只有 `session_lock`/
  `idle_notify` 这些）。要自己写 global + session/frame 状态机。
- 优点：标准协议，客户端生态在迁移；per-window source 天然支持"窗口缩略图"。
- 代价：协议面大（session、frame、constraint、dmabuf/shm buffer、ready/failed），
  估计 400–600 行 + 一堆协议细节调试；本机没有现成客户端能测（要自己写测试客户端）。

### B. `wlr-screencopy-unstable-v1`（事实标准，grim/waybar 用）

- **现状**：`wayland-protocols-wlr` 0.3.12 已在依赖树里（smithay re-export 了），
  协议代码生成免费；服务端逻辑比 A 小得多（manager + frame 两个接口）。
- 优点：能立刻让 grim 这类工具可用；实现量约 150–250 行。
- 缺点：**只能截输出区域**，不是"窗口"。窗口缩略图 = 截窗口所在的矩形区域 ——
  被别的窗口盖住时会把遮挡内容也截进去（对 Dock 预览是可接受的降级，
  GNOME 早期也是这么做的）。
- 附加条件：需要 snapshot 里带**窗口几何**（`x/y/w/h`），Shell 才知道截哪。

### C. 私有方案：合成器把窗口渲染成 dmabuf，经控制面 socket 传 fd 给 Shell

- 思路：`sendmsg` 带 `SCM_RIGHTS` 把 dmabuf fd 送过去；Shell 用
  **GTK 4.14 的 `GdkDmabufTextureBuilder`**（GDK 已支持）直接建纹理显示。
- 优点：只服务我们自己的 Shell，不需要实现完整协议；能给"纯窗口"纹理
  （不受遮挡影响），这正是 Dock 想要的。
- 缺点：**私有接口**（第三方工具用不了）；要处理 dmabuf 分配、渲染、fd 传递、
  生命周期（客户端重建纹理的时机）。约 200–300 行，但调试面在"fd/格式/修饰符"上，
  容易卡在驱动细节（尤其 modifier）。

## 3. 建议：**先 B 后 A**，C 只作为 Dock 预览的兜底

```
第一步（本次要做的）
  wlr-screencopy（区域截图）
    → 打通"渲染到客户端 buffer"这条链路（shm + dmabuf 两种 buffer）
    → 立刻有可验证的产出：grim 能截图；Dock 预览用"窗口区域"先跑起来
第二步
  把 Step 1 的"渲染到 buffer"封装成可复用函数
    → 实现 ext-image-copy-capture 的 per-window source（真正的窗口纹理）
    → Dock 预览切换到窗口源，遮挡问题消失
```

理由：**两条路共用同一块最难的代码**（把 scene 渲染进客户端给的 buffer），
先把这块用小协议验证通，再套大协议只需加状态机。

## 4. 实施要点（第一版：wlr-screencopy）

1. **协议注册**：`zwlr_screencopy_manager_v1` global；`capture_output` /
   `capture_output_region` 创建 frame 资源。
2. **frame.copy(buffer)** / `copy_with_damage(buffer)`：
   - 校验 buffer（shm 必须是 `Argb8888`/`Xrgb8888`；dmabuf 检查尺寸）
   - 用 `GlesRenderer` 渲染**该区域**：
     - dmabuf：`renderer.bind(&dmabuf)` 得到 target，直接渲染
     - shm：渲染到 `Offscreen<GlesTexture>` → `ExportMem::copy_framebuffer`
       得到映射 → memcpy 进客户端 mmap
   - 成功 → `frame.ready(sec_hi, sec_lo, tv_sec_hi, tv_sec_lo)`；失败 → `failed()`
3. **几何来源**：`Space` + 我们自己的 scene（和屏幕上一致），另外要注意
   `Transform::Flipped180`（winit/GL 后端特有的翻转），截图要再翻回去。
4. **Snapshot 增加窗口几何**：`WindowInfo { x, y, w, h }`，Shell 才知道截哪块。
5. **测试**：本机有 `grim` 就先用它；没有就写一个 20 行的 wayland 测试客户端
   （绑定 manager → capture_output → shm buffer → 落盘 PNG）。

## 5. 风险

| 风险 | 缓解 |
|---|---|
| shm 导出格式/stride 不匹配 | 先固定 `Argb8888`，用 1 个已知色块场景对拍像素 |
| 截图上下颠倒 | 和 M0 的 `Transform::Flipped180` 是同一个坑，先假设要翻，用图对比 |
| dmabuf modifier 不支持 | modifier 用 `LINEAR`（`DrmModifier::Linear`），失败就退回 shm |
| 没有现成客户端 | 仓库里放 `scripts/capture-test.rs`（就是一个最小 wayland 客户端） |

## 6. 实现笔记（落地后补）

### 6.1 代码位置

| 文件 | 内容 |
|---|---|
| `crates/mojia-comp/src/handlers/screencopy.rs` | manager + frame 两个接口的 Dispatch、frame 生命周期、拷进 shm |
| `crates/mojia-comp/src/backend/mod.rs` | `BackendHandle::capture_region()` + `CaptureFrame` |
| `crates/mojia-comp/src/backend/winit.rs` | 真正渲染：离屏纹理 → `OutputDamageTracker::render_output` → `copy_texture` 读回 |
| `crates/mojia-capture-test/` | 最小测试客户端（本来想用 grim，本机没装） |

### 6.2 渲染链路（关键 API）

```rust
// 1) 整块输出的离屏纹理（GL 纹理，不是 dmabuf）
let mut texture = <GlesRenderer as Offscreen<GlesTexture>>::create_buffer(
    renderer, Fourcc::Abgr8888, size_in_buffer_coords)?;
// 2) 绑定它、用和屏幕上完全相同的 scene 渲染
let mut framebuffer = renderer.bind(&mut texture)?;
OutputDamageTracker::from_output(&output)
    .render_output(renderer, &mut framebuffer, 0, &elements, CLEAR_COLOR)?;
// 3) 读回指定区域
let mapping = renderer.copy_texture(&texture, region_in_buffer, Fourcc::Argb8888)?;
let pixels = renderer.map_texture(&mapping)?;
```

注意 `Offscreen::create_buffer` 要的是 **Buffer 坐标系**的尺寸，
`copy_texture` 也是 Buffer 坐标 —— 逻辑坐标要乘 `scale` 再取整。

### 6.3 新踩的坑：**垂直翻转**

第一版截图整幅上下颠倒（面板在底部、Dock 在顶部），文字还能读但布局反了。
原因是 GL 纹理原点在**左下**，`map_texture` 出来的行是自下而上的。

翻转时**只翻行序、不翻列序**（我一开始以为要 180° 旋转，结果文字变成镜像了）——
验证方法：把 PPM 分别做 `-flip` 和 `-rotate 180` 对比原屏幕截图，只有 `-flip` 是对的。

### 6.4 当前能力与限制

| 项 | 状态 |
|---|---|
| `capture_output`（整输出） | ✅ 实测 2560×1600 / stride 10240 |
| `capture_output_region`（区域） | ✅ 实测 320×220 逻辑区域 → 640×440 像素 |
| shm + `Argb8888` | ✅ |
| dmabuf buffer | 实现但**未验证**；且只支持整输出（区域要偏移，暂不支持） |
| `overlay_cursor` 标志 | 忽略：**总是**把光标画进截图 |
| `copy_with_damage` | 按整帧处理（不发增量 `buffer` 事件） |
| 多输出 | 只截请求的那个输出；`capture_output_region` 的坐标按该输出的逻辑坐标解释 |

### 6.5 Dock 悬停缩略图（已落地）

![Dock 悬停预览](images/m4-dock-thumbnail.png)

截图能用了，Dock 的悬停预览就顺手接通了：

1. **快照补窗口几何**：`WindowInfo` 加 `x/y/width/height`（外框矩形，X11 窗口连
   标题栏一起算），Shell 才知道该截屏幕哪一块。
2. **Shell 自己连一条 Wayland 连接**（`mojia-shell/src/thumbnail.rs`）：
   GDK 不暴露任意 wlr 协议，与其去掏 `wl_display` 劫持它的事件队列，不如新开一条
   连接——多一条客户端连接对合成器没有额外负担，也完全不干扰 GTK。
   截图在工作线程里做（`roundtrip` 是阻塞的），结果走 `async_channel` 回主线程。
3. **Dock 悬停 350ms 后抓图** → `gdk::MemoryTexture` → `GtkPicture` → popover。
   鼠标快速划过一排图标时不会做无用截图（延迟 + 代次号丢弃过期结果）。

#### 这轮踩的两个坑（都很隐蔽）

**① ShmBuffer 必须用 `with_buffer_contents_mut`**
用只读版本 `with_buffer_contents` 拿到 `&[u8]` 再强转写，数据会写进**私有映射**，
客户端永远读不到 —— 现象是"合成器里像素明明是对的（抽样 sum 对得上），
Shell 拿到的却全黑"。这个坑花的时间最久。

**② 区域截图的 y 坐标要从底边量**
`copy_texture` 的坐标是纹理坐标（自下而上），但我们按"从上往下"的屏幕坐标去取，
结果拿到的是一块空背景 + 一条边框线。正确做法：

```rust
let y_px = texture_height - (region_top_y_px + region_height_px);
```

整输出截图不受影响（整块都取，最后统一翻行），所以第一版测整屏是好的、
一测区域就错位 —— 这类"只在部分用例暴露"的坐标系问题最费时间。

**③ GTK popover 不能复用 + 不能挂到窗口上**
- `unparent()` 之后再 `set_parent()`，后续 `popup()` 会静默失败（`is_visible()` 为 false）
- 挂到 toplevel 窗口本身算不出锚点，同样弹不出来
- 最后按右键菜单的成功做法：**每次悬停新建一个 popover，挂到图标容器上**

还有一条：`popup()` 会触发 enter/leave 事件，回调里会 `borrow()` 同一格
`RefCell` —— 跨 GTK 调用持有 `RefMut` 会 panic（`RefCell already mutably borrowed`）。
现在都是"取出控件 → 释放借用 → 再调 GTK"。

### 6.6 Alt-Tab 缩略图（已落地）

![切换器缩略图](images/m4-switcher-thumbnail.png)

切换器复用了同一套截图 worker：

- 选中项异步抓一张缩略图（320×200 上限），抓到之前先显示应用图标；
- 结果按**窗口 id 缓存**，在同一个 app 的多个窗口之间来回切换不会重复截图；
- 用「代次号 + 当前选中 id」双保险丢弃过期结果（切换器已经关了 / 已经切到别人）。

实现细节：worker 在 `main.rs` 里**只创建一次**，Dock 悬停预览和切换器共用
（一条 Wayland 连接就够），避免每个组件各开一条。

### 6.7 下一步

1. `overlay_cursor` 传 1 时不画光标（现在是永远带光标）
2. dmabuf 目前只支持整输出（区域会偏移，见下方限制）
3. 有了"渲染到指定 buffer"这块，就可以照方案 A 实现
   `ext-image-copy-capture` 的 **per-window source** → Dock 悬停预览拿到的就是
   纯窗口纹理（**不受遮挡影响**，现在被别的窗口盖住会连遮挡一起截进来）

---

## 8. 修正：缩略图不能用"截屏幕区域"（这次真的改了）

第 6.5 节那套（Shell 用 `wlr-screencopy` 截"窗口所在的屏幕矩形"）在有窗口互相
遮挡时是错的：截到的是**屏幕上那块区域**，遮挡它的窗口、Dock、面板、
甚至正在显示的预览浮层自己都会被截进去（实测：预览里套着上一张预览）。

### 8.1 现在怎么做的（临时私有通道）

- 合成器侧：`scene::window_thumbnail_elements()` → `backend::capture_window_frame()`
  **只渲染这个窗口自己的元素树**（含 X11 服务端装饰），等比缩到 ≤360×220，
  RGBA 走控制面 `ServerMessage::Thumbnail`（base64）回给 Shell；
- Shell 侧：`thumbnail.rs` 不再连 Wayland 抓 screencopy，改成请求
  `Request::WindowThumbnail { id, width, height }`。

这跟 COSMIC 的 `render_window_to_buffer()`、niri 的"渲染 mapped 元素到离屏"是
同一种做法，**但不是标准协议**：只有我们自己的 Shell 能用，第三方工具
（portal、OBS、grim 之外的截图器）还是只能拿 `wlr-screencopy` 的区域截图。

### 8.2 顺手修掉的真 bug：窗口位置偏移 `geometry().loc`

`Window::render_elements()` 画的是 **surface 缓冲**的左上角，而带客户端装饰的
窗口（GTK 的阴影）缓冲比"窗口几何"大一圈，`geometry().loc` 就是这个偏移
（本机实测 61×55 像素）。以前两处都当它是 0：

- **场景渲染**：窗口在屏幕上整体偏右下 ~60px —— 吸附到左半屏时左边留一条缝、
  右边被裁掉一块；
- **缩略图**：左边/上边多出一条背景带。

现在 `render_window_elements()` 统一接收"可见矩形左上角"，内部减掉
`geometry().loc` 再去画缓冲。验证：全屏快照里窗口可见边缘正好落在 (310,200)，
缩略图首列就是窗口内容（不再有黑边）。

### 8.3 下一步（标准做法）

`ext-image-copy-capture` + `ext-image-capture-source` + `ext-foreign-toplevel-list`
（wayland-protocols 的 staging 里有协议定义；smithay 0.7 有 foreign-toplevel-list，
但没有 image-copy-capture，要自己写状态机）。落地后：Shell 改用标准协议，
这里的私有通道删掉。

---

## 9. 方案 A 落地：`ext-image-copy-capture`（标准协议，per-window）

§8 那个"私有控制面通道"是临时方案：像素对了，但只有我们自己的 Shell 能用。
现在按原计划补上了方案 A，**私有通道已删除**。

### 9.1 服务端（`crates/mojia-comp/src/handlers/image_copy_capture.rs`）

| 全局对象 | 作用 |
|---|---|
| `ext_foreign_toplevel_list_v1` | 窗口对外的句柄（smithay 已有实现，我们接上生命周期） |
| `ext_output_image_capture_source_manager_v1` | output source |
| `ext_foreign_toplevel_image_capture_source_manager_v1` | **toplevel source**（按窗口） |
| `ext_image_copy_capture_manager_v1` | session / frame 状态机 |

- 句柄生命周期跟着窗口走：注册时 `new_toplevel`、标题变时 `send_title/send_app_id/done`、
  窗口销毁时 `send_closed` 并给相关 session 发 `stopped()`
- 窗口对外标识符落进 `WindowEntry::foreign_identifier`，并在快照的
  `WindowInfo::foreign_identifier` 里给 Shell —— Shell 拿它指认"要截哪个窗口"
- 渲染直接复用后端已有的两条路径：output → `capture_region()`，
  toplevel → `capture_window()`（**只画那个窗口的元素树**）
- 只广播 shm 格式（`Argb8888`/`Xrgb8888`）：dmabuf 需要"窗口渲进 dmabuf"，
  还没有；协议允许只支持 shm
- `create_pointer_cursor_session` → `post_error`（光标本来就画在图里）

### 9.2 客户端

- `mojia-capture-test --icc-output <ppm>`：整输出
- `mojia-capture-test --icc-toplevel <ppm> --app-id <id>`：**按窗口**（实测 360×504，
  内容就是计算器本身，没有遮挡物、没有黑边）
- Shell 的 `thumbnail.rs` 重写成同一个协议：按 `foreign_identifier` 找句柄 →
  create source/session/frame → 拿 shm 像素 → 本地盒式缩放到 ≤360×220（有单测）

### 9.3 现在三条路径并存，各管一件事

| 路径 | 谁在用 | 语义 |
|---|---|---|
| `wlr-screencopy` | grim / waybar 这类工具 | 输出区域截图（**保留**） |
| `ext-image-copy-capture` + output source | 新工具、我们的测试客户端 | 整个输出 |
| `ext-image-copy-capture` + toplevel source | Shell 缩略图、将来的 portal | **单个窗口**，不受遮挡影响 |

实测（同一次会话里顺序跑）：

```
wlr-screencopy            → 1280x800 stride 5120   ✅
icc output source         → 1280x800               ✅
icc toplevel source       → 360x504（就是那个窗口） ✅
```

### 9.4 还没做

- dmabuf 目标（toplevel 渲进客户端 dmabuf）——需要一条"窗口 → dmabuf"的渲染路径
- `damage` 增量（现在每帧整块）
- 光标 session（`create_pointer_cursor_session` 目前直接报 unsupported）

---

## 10. dmabuf 目标：客户端直接把 GPU 缓冲交给合成器

§9 只广播了 shm 格式（客户端要走"读回内存 + memcpy"）。现在两条路径都支持 dmabuf。

### 10.1 服务端

- session constraints 现在会广播 `dmabuf_device`（渲染节点 dev_t）和
  `dmabuf_format`（按 fourcc 归组，每条带一组 modifier）——
  数据来自 `EGLDevice::try_get_render_node()` + `display().dmabuf_render_formats()`
- 拿不到渲染节点（例如嵌套后端在纯 GLX 环境里）就**只广播 shm**，协议允许
- `attach_buffer` 时用 `get_dmabuf(buffer)` 分叉：
  - output source → `capture_region_to_dmabuf()`
  - toplevel source → 新增的 `capture_window_to_dmabuf()`
- 两者都是"渲到离屏纹理 → 整张贴进 dmabuf"，所以和 shm 路径用的是**同一段渲染代码**
  （`render_window_into_texture()` / `render_scene_into_texture()` + `blit_texture_into_dmabuf()`）

### 10.2 客户端

`mojia-capture-test --icc-toplevel <ppm> --app-id <id> --dmabuf`：

1. 读约束里的 `dmabuf_device` → `DrmNode::from_dev_id()` 拿到节点路径
2. 用 `gbm` 在该节点上按广播的 fourcc/modifier 分配缓冲区
3. 用 `zwp_linux_dmabuf_v1` 包成 `wl_buffer`（`create_immed`）提交
4. 等 `ready`（像素在 GPU 缓冲里，测试客户端不读回）

### 10.3 怎么验证

dmabuf 只有在**真有渲染节点**的会话里才可能工作（嵌套后端广播不了），
所以用一条命令自检：

```sh
MOJIA_CAPTURE_SELFTEST=org.gnome.Calculator \
  scripts/go-drm.sh --command gnome-calculator
```

`go-drm.sh` 会等 Wayland socket 出现（最多 30s）+ 3 秒后再跑 shm + dmabuf 两次
截图，结果写进 `~/mojia-drm.log`（找 `=== capture selftest` 那几段）。

注意自检进程在 `exec drm-session.sh` **之前**就启动了，所以 `XDG_RUNTIME_DIR`
和 socket 名由它自己准备（不能指望 drm-session.sh 后面才设的环境变量）。

嵌套后端（没有渲染节点）里 dmabuf 会如实报告"跳过"并退出码 4 —— 不是失败，
只是这个会话没这个能力。

### 10.4 还没做

- `damage` 增量（每帧整块）
- cursor session（`create_pointer_cursor_session` 报 unsupported，光标已在图里）

---

## 11. 一次"EGL 初始化失败"的排查（不是代码问题）

在 DRM 会话里跑 dmabuf 自检时，合成器起不来，日志三连：

```
ERROR [EGL] 0x3003 (BAD_ALLOC) eglQueryDevicesEXT: Failed to allocate device list
ERROR [EGL] 0x3001 (NOT_INITIALIZED) eglInitialize: DRI2: gbm device using incorrect/incompatible backend
ERROR drm::device::atomic: Failed to restore previous state. Error: Invalid argument
```

看着像"我们的 gbm/EGL 用法不对"，实际根因是**显卡驱动升级后没重启**：

```
/sys/module/nvidia/version = 580.178.04     ← 内核里跑着的模块
libnvidia-glcore.so.580.196.07              ← 磁盘上的用户态库（刚被升级）
nvidia-smi → Failed to initialize NVML: Driver/library version mismatch
```

新进程加载新库 + 旧模块 → NVIDIA 的 EGL 起不来（BAD_ALLOC）→ glvnd 退回 Mesa →
Mesa 拿到 nvidia 的 gbm device，报 `DRI2: ... incompatible backend`。
已经在跑的 GNOME/X 会话不受影响（它启动时加载的是旧库），所以"桌面还好好的，
只有新起的合成器起不来"。

**处理**：重启（或至少重载 nvidia 模块）。重启后
`/sys/module/nvidia/version` 应该等于库版本，`nvidia-smi` 正常。

顺手加了 `explain_egl_failure()`：EGL 初始化失败时自动对比
`/sys/module/nvidia/version` 和 `libnvidia-glcore.so.*`，不一致就直接在日志里
给出这个结论和解决办法 —— 免得下次又在 gbm/EGL 用法上白找一圈。

### 11.1 重启之后又是另一种失败：nouveau 抢走显卡

```
NVRM: GPU 0000:01:00.0 is already bound to nouveau.
NVRM: The NVIDIA probe routine was not called for 1 device(s).
nvidia-smi → couldn't communicate with the NVIDIA driver
lsmod: nouveau 81 用户；/sys/bus/pci/devices/0000:01:00.0/driver -> nouveau
```

驱动升级 → 重启 → `nouveau` 先绑定 GPU，nvidia 模块虽然 load 成功（DKMS 已装好、
签名也在）但探测不到设备。**这台机器的两种"驱动问题"其实是同一件事的两面**：

| 时机 | 现象 | 根因 |
|---|---|---|
| 升级后不重启 | 新进程 EGL 全崩（BAD_ALLOC → 退回 Mesa） | 内核旧模块 + 磁盘新库 |
| 升级后重启 | nvidia-smi 失败、nvidia EGL 不可用 | nouveau 先抢到 GPU |

处理（永久，需要 sudo + 重启一次）：

```sh
printf 'blacklist nouveau\noptions nouveau modeset=0\n' | sudo tee /etc/modprobe.d/blacklist-nouveau.conf
sudo update-initramfs -u
sudo reboot
```

止血（别让无人值守升级再把驱动换掉）：`sudo apt-mark hold nvidia-driver-580-open nvidia-dkms-580 libnvidia-gl-580`

**注意**：nouveau（Mesa）自己是有 EGL/GBM 的 —— `mojia-comp --drm-check` 现在会打印

```
OK   opened via libseat · master=true · EGL/GLES ready · 159 dmabuf formats
GPU driver: nouveau
```

也就是说 nvidia 没修好之前，合成器照样能跑（只是没有 nvidia 专有栈的性能）。
`--drm-check` 的 `GPU driver:` 那一行就是为了一眼看清现在是谁在驱动显卡。

### 11.2 一条命令跑完 tty3 自检：`scripts/tty3-check.sh`

VT 上打字难受、也复制不了，所以把整条链路压进一个脚本（屏幕输出**只有 ASCII**，
VT 字体没有中文字形）：

```sh
# 在 Ctrl+Alt+F3 的文本 VT 上，普通用户登录后：
cd ~/workspace/mojia && scripts/tty3-check.sh
```

四步：

1. **驱动自检**：跑 `--drm-check`，打印 `GPU driver:` / `EGL/GLES ready` /
   `dmabuf formats`；如果 libseat 没有活动会话（也就是你在图形会话里误跑），
   **直接停在这里**，不去占屏
2. **二进制**：三个可执行文件是否都在（缺了会提示先去图形会话里 build）
3. **起会话 + 自检**：`MOJIA_CAPTURE_SELFTEST=<APP> scripts/go-drm.sh --command <CMD>`，
   看门狗 60 秒后自动退出，不需要按键
4. **结论**：从日志里挑出 selftest 段，打印

```
  toplevel + shm   : OK
  toplevel + dmabuf: OK | SKIPPED (no dmabuf device in this session) | FAILED
```

   再把原始细节的**非 ASCII 字符剔掉**后附在后面（VT 上能读）。

可调：`APP=org.gnome.Calculator`（截哪个应用）、`CMD=gnome-calculator`（起哪个程序）。

### 11.3 dmabuf 自检 segfault 的真凶：`gbm_surface` + `lock_front_buffer`

第一次在真机（nvidia）上跑 dmabuf 自检，客户端直接段错误：

```
合成器广播的 dmabuf：device=Some("0xe280") formats=[(…, [216172782120099856, …])]
分配 dmabuf：node=/dev/dri/renderD128 fourcc=0x34325241 modifier=0x300000000606010 360x492
Segmentation fault (core dumped)
```

根因在**测试客户端**，不在合成器：它用 `gbm.create_surface_with_modifiers()` 建了一个
`gbm_surface`，然后 `lock_front_buffer()` —— 但 surface 从来没渲染过，**没有 front
buffer**，libgbm 里对空指针解引用，直接崩。

给别人的 dmabuf 根本不该用 `gbm_surface`（那是"我要渲染到屏幕"的语义），
应该用 **`gbm_bo_create_with_modifiers`**：

```rust
let bo = gbm.create_buffer_object_with_modifiers2::<()>(
    width, height, format, std::iter::once(modifier),
    gbm::BufferObjectFlags::RENDERING,
)?;
let fd = bo.fd()?;            // 这块就能包成 wl_buffer
```

顺手加了 `--dmabuf-probe <fourcc> <modifier>`：只做"用 gbm 分配一块 dmabuf"这一步，
**在图形会话里就能跑**（render node 不需要 DRM master），不必每次都切 VT：

```
$ ./target/debug/mojia-capture-test --dmabuf-probe 0x34325241 0x300000000606010
[probe] 4 create_buffer_object ok (stride=1472)
[probe] 5 bo.fd ok (OwnedFd { fd: 5 })
[probe] done
$ ./target/debug/mojia-capture-test --dmabuf-probe 0x34325241 0x0
[probe] create_buffer_object 失败（modifier 不支持？）：Invalid argument (os error 22)
```

第二行也顺便验证了一件事：nvidia 上 **LINEAR 分配会失败**，客户端必须用合成器
广播的那个 tiled modifier（`0x300000000606010`）。我们的客户端本来就是这么做的。

### 11.4 自检输出要写单独的日志文件

第一次自检的结果里 `toplevel + shm: MISSING`，但同一份日志里 shm 明明保存了——
原因是**两个进程往同一个文件里写，一个 create+自己偏移、一个 append**：

- 合成器：`File::create()`（truncate）后按自己的偏移写；
- 自检子 shell：`>>` 追加。

追加把数据写到文件末尾，而合成器随后又回到自己那个**落后的偏移**继续写，
正好把自检的开头几行覆盖掉。

现在自检写 `~/mojia-drm.log.selftest`（独立文件），`tty3-check.sh` 从那里读结论。
合成器的日志保持"每轮 create 截断"，两者互不干扰。

顺手：广播 dmabuf 格式时**跳过 `DrmModifier::Invalid`**（`u64::MAX` 是"无修饰符
信息"的哨兵，客户端拿去分配必然 EINVAL）。

真机实测（nvidia 580.196.07，RTX 5070 Ti）：

```
--- shm ---    已保存 /tmp/selftest-shm.ppm (360x492)
--- dmabuf --- 分配 dmabuf：fourcc=0x34325241 modifier=0x300000000606010
               dmabuf 截图成功：360x492
```

dmabuf 目标通了 —— 合成器把窗口直接画进了客户端的 GPU 缓冲。

### 11.5 cursor session + 伤害增量（顺手补的两块）

**cursor session**（`create_pointer_cursor_session` → `get_capture_session`）现在
真的实现了，不再回 `post_error(unsupported)`：

- session 的 constraints 尺寸 = **光标位图大小**（`PointerElement::physical_size()`），
  只广播 shm（一张 24×24 的图不值得为零拷贝搞一套 dmabuf 约束）
- 帧内容 = 把光标元素渲到离屏纹理（背景清成**全透明**），读回 ARGB8888 —— 客户端
  拿到的是一张带 alpha 的贴图，可以叠在自己画的光标上
- `enter` / `leave` / `position` / `hotspot`：创建时按当前指针位置初始化，
  之后每秒聚合更新一次（`input::pointer_stats_tick` → `update_cursor_sessions`）；
  指针出了捕获区域就发 `leave`；客户端 `destroy` 时从列表里摘掉
- 源已经失效（窗口关了/输出拔了）→ 新 session 直接 `stopped()`

**伤害增量**（DRM）：

```rust
// 以前：age 靠猜（写死 2 → NVIDIA 上拖影；退回 0 → 每帧整屏重绘）
// 现在：直接问 EGL
let age = out.source.egl_surface.buffer_age().unwrap_or(0);
```

`eglQuerySurface(EGL_BUFFER_AGE_EXT)` 给的是这块 buffer 的真实年龄，拿去喂
`OutputDamageTracker`。**必须在 `renderer.bind(egl_surface)` 之前问**（bind 拿走
可变借用）。60 帧统计里 `age_avg=` 就是这一批帧的实际平均年龄 —— 大于 0 说明
伤害跟踪在生效（不再是整屏重绘）。

---

## 12. 截图有了"人的入口"：`<Print>` → 拖选区 → 存盘 + 剪贴板

前面 11 节全在讲**协议**（`wlr-screencopy` / `ext-image-copy-capture`）。协议通了
之后仍然有个尴尬的事实：**桌上没有任何一个地方能按一下截图**。这一节补的是
那个入口。

### 12.1 分工：合成器转发，Shell 做界面

| 谁 | 干什么 |
|---|---|
| `mojia-comp` | 匹配 `<Print>`（`KeyAction::Screenshot`）→ 控制面 `ServerMessage::Screenshot` |
| `mojia-shell` | 截整屏 → 显示覆盖层 → 拖选区 → 裁剪 → 存 PNG → 写剪贴板 → 通知 |

合成器自己不截：选区要拖、按 Esc/回车、写 PNG、碰剪贴板 —— 全是 GTK 的活。
它只负责"有人按了截图键"这一个事实。

### 12.2 **先截屏，再显示覆盖层**

顺序反过来就一定截到自己那张全屏覆盖层（半透明黑 + 选区边框）。所以：

```
按 Print → 工作线程截整屏（这时桌面上什么都没加）
       → 覆盖层把这张图铺上去（压暗 40%）→ 用户拖选区（拖的是本地图上的一块）
       → 松手 → 裁剪 → 存盘 + 剪贴板
```

好处：拖动零延迟（全在本地图上）；中途 Esc 不留任何文件；点击而不拖动 = 取消
（GNOME 也是这个行为），回车 = 整屏。

### 12.3 顺手修掉一个协议实现错误：`overlay_cursor`

第一版截出来的图里**中间有个冻住的光标**。原因：`render_scene_into_texture`
无条件把 `pointer_element` 画进去，而 `wlr-screencopy` 的 `overlay_cursor`
参数被标成了 `overlay_cursor: _`（忽略了）。

现在这个位是真的实现了（`capture_region(state, region, include_cursor)`）：

- `wlr-screencopy`：按客户端的 `overlay_cursor` 走（`grim` 默认 0 = 不含光标）
- `ext-image-copy-capture`：**永远不含光标** —— 光标是单独的 cursor session
- `MOJIA_SNAPSHOT` 快照：含光标（那是给人看"屏幕现在长什么样"的调试图）

### 12.4 图形细节

- 覆盖层是**第 8 个 Shell 组件角色**（`mojia:<token>:screenshot`）：全屏、
  拿键盘（Esc/回车）、画在概览之上、**锁屏之下**（锁屏时不该有人能截屏）
- 选区坐标换算：图是**物理像素**，GTK 给的是逻辑坐标，按 `图宽/控件宽` 换算
  （缩放 1.25 时两者不同，不换算就会截偏）
- 存到 `<图片目录>/截图/Screenshot from 2026-12-06 10-44-13.png`
  （GNOME 的命名规则，文件管理器里排序天然按时间）

### 12.5 无头会话怎么测（因为自动化里没人能按 Print）

两个调试钩子，只用于回归：

```
MOJIA_SCREENSHOT_AFTER=4          # 合成器启动 4 秒后自己发一次截图请求
MOJIA_SCREENSHOT_AUTO=full        # Shell 拿到整屏就落盘（=x,y,w,h 则裁那块）
MOJIA_SCREENSHOT_DIR=/tmp/out     # 存到别处，别污染 ~/图片
```

xvfb 实测：

```
INFO mojia_comp::wm: 截图请求：交给 Shell 做选区界面
INFO mojia_shell::screenshot: 截图：整屏已抓到 width=1280 height=800
INFO mojia_shell::screenshot: 截图已保存 path=/tmp/shots-out/截图/Screenshot from ...png
```

- 整屏：1280×800 PNG，内容真的是桌面（面板/时钟/Dock），**没有光标**
- `MOJIA_SCREENSHOT_AUTO=200,200,400,300` → PNG 头里 `width=400 height=300`

裁剪本身是纯函数 `crop()`，三个单测：正常矩形 / 拖出边界夹取 / 零尺寸。
