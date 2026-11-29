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
| dmabuf buffer | ❌ 回 `failed`（grim 默认走 shm，不受影响） |
| `overlay_cursor` 标志 | 忽略：**总是**把光标画进截图 |
| `copy_with_damage` | 按整帧处理（不发增量 `buffer` 事件） |
| 多输出 | 只截请求的那个输出；`capture_output_region` 的坐标按该输出的逻辑坐标解释 |

### 6.5 下一步

1. dmabuf buffer 支持（`renderer.bind(&dmabuf)` 直接渲进去，免一次内存拷贝）
2. `overlay_cursor` 传 1 时不画光标
3. 有了"渲染到指定 buffer"这块，就可以照 docs 里的方案 A 实现
   `ext-image-copy-capture` 的 **per-window source** → Dock 悬停预览拿到的就是
   纯窗口纹理（不受遮挡影响）
