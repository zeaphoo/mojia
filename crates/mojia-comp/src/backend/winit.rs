//! nested 后端：合成器跑在宿主 X11/Wayland 会话的一个窗口里，便于快速迭代。

use std::{cell::RefCell, error::Error, rc::Rc, time::Duration};

use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        renderer::{
            damage::OutputDamageTracker,
            element::{solid::SolidColorRenderElement, AsRenderElements, Kind},
            gles::GlesRenderer,
            ImportDma,
        },
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    output::{Mode, Output, PhysicalProperties, Scale as OutputScale, Subpixel},
    reexports::calloop::EventLoop,
    utils::{Rectangle, Scale, Transform},
    wayland::dmabuf::ImportNotifier,
};
use tracing::{info, warn};

use crate::{
    backend::BackendHandle,
    draws::CustomRenderElements,
    state::Mojia,
};

/// 背景色（GNOME 暗色主题的近似值）
const CLEAR_COLOR: [f32; 4] = [0.055, 0.059, 0.078, 1.0];

pub struct WinitHandle(Rc<RefCell<WinitGraphicsBackend<GlesRenderer>>>);

impl BackendHandle for WinitHandle {
    fn request_repaint(&self) {
        // 渲染期间会持有可变借用，此时忽略即可：那一帧本来就会画上最新状态
        if let Ok(backend) = self.0.try_borrow() {
            backend.window().request_redraw();
        }
    }

    fn capture_window_to_dmabuf(
        &self,
        state: &mut Mojia,
        window: &smithay::desktop::Window,
        dmabuf: &Dmabuf,
    ) -> Result<(), String> {
        let mut backend_ref = self
            .0
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙".to_string())?;
        let bound = backend_ref.bind();
        match bound {
            Ok((renderer, framebuffer)) => {
                drop(framebuffer);
                crate::backend::capture_window_into_dmabuf(renderer, state, window, dmabuf)
            }
            Err(err) => Err(format!("绑定渲染器失败：{err}")),
        }
    }

    fn capture_cursor(
        &self,
        state: &mut Mojia,
        size: (i32, i32),
    ) -> Result<crate::backend::CaptureFrame, String> {
        let mut backend_ref = self
            .0
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙".to_string())?;
        let bound = backend_ref.bind();
        match bound {
            Ok((renderer, framebuffer)) => {
                drop(framebuffer);
                crate::backend::capture_cursor_frame(renderer, state, size)
            }
            Err(err) => Err(format!("绑定渲染器失败：{err}")),
        }
    }

    fn capture_window(
        &self,
        state: &mut Mojia,
        window: &smithay::desktop::Window,
        target: (i32, i32),
    ) -> Result<crate::backend::CaptureFrame, String> {
        let mut backend_ref = self
            .0
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙".to_string())?;
        let bound = backend_ref.bind();
        match bound {
            Ok((renderer, framebuffer)) => {
                drop(framebuffer);
                crate::backend::capture_window_frame(renderer, state, window, target)
            }
            Err(err) => Err(format!("绑定渲染器失败：{err}")),
        }
    }

    fn capture_region(
        &self,
        state: &mut Mojia,
        output: &smithay::output::Output,
        region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        include_cursor: bool,
    ) -> Result<crate::backend::CaptureFrame, String> {
        // 嵌套后端只有一块屏：`output` 参数用不上，但保留签名一致
        let _ = output;
        let mut backend_ref = self
            .0
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙".to_string())?;
        let size = backend_ref.window_size();
        let bound = backend_ref.bind();
        match bound {
            Ok((renderer, framebuffer)) => {
                // 绑定只是为了让 current context 指向窗口；真正的绘制在离屏纹理上
                drop(framebuffer);
                let output = state
                    .space
                    .outputs()
                    .next()
                    .cloned()
                    .ok_or_else(|| "没有输出".to_string())?;
                crate::backend::capture_region_frame(
                    renderer,
                    state,
                    &output,
                    (size.w, size.h),
                    region,
                    include_cursor,
                )
            }
            Err(err) => Err(format!("绑定渲染器失败：{err}")),
        }
    }

    fn capture_region_to_dmabuf(
        &self,
        state: &mut Mojia,
        output: &smithay::output::Output,
        _region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        dmabuf: &Dmabuf,
    ) -> Result<(), String> {
        let _ = output;
        let mut backend_ref = self
            .0
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙".to_string())?;
        let size = backend_ref.window_size();
        let bound = backend_ref.bind();
        match bound {
            Ok((renderer, framebuffer)) => {
                drop(framebuffer);
                let output = state
                    .space
                    .outputs()
                    .next()
                    .cloned()
                    .ok_or_else(|| "没有输出".to_string())?;
                crate::backend::capture_into_dmabuf(
                    renderer,
                    state,
                    &output,
                    (size.w, size.h),
                    dmabuf,
                )
            }
            Err(err) => Err(format!("绑定渲染器失败：{err}")),
        }
    }

    fn pending_flip(&self) -> bool {
        // 嵌套后端是"渲染完就算"，没有 in-flight flip
        false
    }

    fn set_dpms(&self, _state: &mut Mojia, on: bool) {
        // 嵌套后端做不到真熄屏（窗口是宿主的）。熄屏时 scene 不画东西 +
        // 清屏色换成纯黑，观感上就是黑屏；碰键鼠立刻恢复。
        info!(on, "嵌套后端没有 DPMS，只能画黑");
    }

    fn compensate_transform(&self, transform: Transform) -> Transform {
        // **嵌套后端也要补偿**：它的 `Output` 一样挂 `Flipped180`（见下面的
        // `change_current_state`）。一开始我以为只有 DRM 需要，结果 Shell 一启动
        // 就把 `display-transform=normal` 推下来 —— 内部方向被改成 Normal，
        // 整个桌面在嵌套会话里上下颠倒。教训：这类"渲染约定"和后端无关，
        // 两个后端必须走同一条换算。
        crate::backend::flip_compose(transform)
    }

    fn apply_output_changes(
        &self,
        state: &mut Mojia,
        changes: &[crate::backend::OutputChange],
    ) -> Result<(), String> {
        // 嵌套后端：输出的像素尺寸由**宿主窗口**决定，我们没有 modeset 的余地。
        // 明确拒绝改分辨率（而不是接受了却不生效），变换/缩放/位置照做。
        if changes.iter().any(|change| change.mode.is_some()) {
            return Err("嵌套后端不支持改分辨率（窗口大小由宿主决定）".into());
        }
        for change in changes {
            let Some(output) = state
                .space
                .outputs()
                .find(|output| output.name() == change.output_name)
                .cloned()
            else {
                return Err(format!("没有这个输出：{}", change.output_name));
            };
            if !change.enabled {
                return Err("拒绝关掉唯一的输出".into());
            }
            let location = output.current_location();
            let position = change.position.unwrap_or((location.x, location.y));
            // 用户方向 → 内部方向（和 DRM 一样要复合一层翻转）
            let transform = crate::backend::flip_compose(
                change
                    .transform
                    .unwrap_or_else(|| crate::backend::flip_compose(output.current_transform())),
            );
            let scale = change
                .scale
                .map(OutputScale::Fractional)
                .unwrap_or_else(|| output.current_scale());
            output.change_current_state(None, Some(transform), Some(scale), Some(position.into()));
            state.space.map_output(&output, position);
        }
        state.refresh_work_area();
        state.mark_dirty();
        Ok(())
    }

    fn import_dmabuf(&self, dmabuf: &Dmabuf, notifier: ImportNotifier) {
        match self.0.try_borrow_mut() {
            Ok(mut backend) => {
                if backend.renderer().import_dmabuf(dmabuf, None).is_ok() {
                    let _ = notifier.successful::<crate::state::Mojia>();
                } else {
                    warn!("dmabuf 导入失败");
                    notifier.failed();
                }
            }
            Err(_) => notifier.failed(),
        }
    }
}

/// 建立 dmabuf 全局：优先用带 feedback 的 v4（Mesa 需要），失败则退回 v3。
pub fn init(
    event_loop: &mut EventLoop<'static, Mojia>,
    state: &mut Mojia,
) -> Result<(), Box<dyn Error>> {
    let (backend, winit_source) = winit::init::<GlesRenderer>()?;
    let backend = Rc::new(RefCell::new(backend));

    // ---- 输出 ----
    let mode = Mode {
        size: backend.borrow().window_size(),
        refresh: 60_000,
    };

    let output = Output::new(
        "mojia-0".to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Mojia".into(),
            model: "Nested".into(),
        },
    );
    let _global = output.create_global::<crate::state::Mojia>(&state.display_handle);
    // 注意：winit/GL 后端的帧缓冲原点在左下，必须用 Flipped180，否则整个桌面上下颠倒
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(OutputScale::Fractional(1.0)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);

    state.space.map_output(&output, (0, 0));
    // 和 DRM 后端用同一句措辞：自检脚本按它统计"接管了几块屏"
    info!(
        connector = "mojia-0",
        width = mode.size.w,
        height = mode.size.h,
        "输出已映射到 space"
    );

    // ---- 可选的虚拟第二输出（只给**开发/自检**用）----
    //
    // `MOJIA_VIRTUAL_OUTPUT=1920x1080` 会在嵌套会话里多造一块"屏"：它没有 scanout
    // （画不到宿主窗口上），但 `wl_output` / `zxdg_output` 事件是真的，所以
    // **Shell 会为它建一个面板、合成器会按多输出逻辑排版**。
    //
    // 用途：手头只有一台显示器时，也能验证多输出那条链路（每屏一个面板、
    // 每屏独立配置、`output_areas()` 的窗口归属）。真·双屏仍然需要真机。
    if let Ok(spec) = std::env::var("MOJIA_VIRTUAL_OUTPUT") {
        let parsed: Option<(i32, i32)> = spec
            .split_once(['x', 'X'])
            .and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)));
        match parsed {
            Some((width, height)) if width > 0 && height > 0 => {
                let model = Mode {
                    size: (width, height).into(),
                    refresh: 60_000,
                };
                let virtual_output = Output::new(
                    "mojia-virtual-1".to_string(),
                    PhysicalProperties {
                        size: (0, 0).into(),
                        subpixel: Subpixel::Unknown,
                        make: "Mojia".into(),
                        model: "Virtual".into(),
                    },
                );
                virtual_output.create_global::<crate::state::Mojia>(&state.display_handle);
                let position = (mode.size.w, 0);
                virtual_output.change_current_state(
                    Some(model),
                    Some(Transform::Normal),
                    Some(OutputScale::Fractional(1.0)),
                    Some(position.into()),
                );
                virtual_output.set_preferred(model);
                state.space.map_output(&virtual_output, position);
                info!(
                    connector = "VIRTUAL-1",
                    width,
                    height,
                    "输出已接管并映射到 space（虚拟输出，仅供自检）"
                );
                info!(
                    outputs = 2,
                    position_x = position.0,
                    desktop_width = mode.size.w + width,
                    "多输出：桌面已加宽"
                );
            }
            _ => warn!(spec = %spec, "MOJIA_VIRTUAL_OUTPUT 写法不对（要 WxH）"),
        }
    }

    // ---- dmabuf / EGL ----
    {
        let mut backend_ref = backend.borrow_mut();
        let renderer = backend_ref.renderer();
        let (dmabuf_state, dmabuf_global, dmabuf_feedback, capture_targets) =
            crate::backend::init_dmabuf(renderer, &state.display_handle);
        // 注意：wl_drm（ImportEgl::bind_wl_display）需要 smithay 的 use_system_lib 特性，
        // 且只对老 Mesa 客户端有用；现代客户端走 linux-dmabuf 即可。
        state.dmabuf_state = dmabuf_state;
        state.dmabuf_global = Some(dmabuf_global);
        state.dmabuf_feedback = dmabuf_feedback;
        if let Some((device, formats)) = capture_targets {
            state.capture_dmabuf_device = Some(device);
            state.capture_dmabuf_formats = formats;
        }
    }

    // ---- 光标 ----
    let cursor = crate::cursor::load_cursor(1);
    state.pointer_element.set_buffer(cursor.buffer, cursor.hotspot, cursor.size);

    // ---- 让子进程默认连到我们 ----
    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    state.backend = Some(Rc::new(WinitHandle(backend.clone())));
    state.mark_dirty(); // 触发第一帧

    crate::backend::log_snapshot_config();
    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    let output_for_events = output.clone();
    let mut frame_count: u64 = 0;

    // frame callback 的"叫醒"定时器。
    //
    // 和 DRM 后端同一个道理：客户端要了 `wl_surface.frame` 回调但没提交 buffer 时，
    // 合成器这边看不到脏区。20ms 看一眼（嵌套后端只是开发用，够快就行）。
    {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        let timer = Timer::from_duration(std::time::Duration::from_millis(20));
        let _ = event_loop.handle().insert_source(timer, |_, _, state: &mut Mojia| {
            let again = TimeoutAction::ToDuration(std::time::Duration::from_millis(20));
            if !state.needs_redraw && crate::scene::has_pending_frames(state) {
                state.wake_count += 1;
                tracing::debug!("有客户端在等 frame callback，主动出一帧");
                state.needs_redraw = true;
                if let Some(backend) = state.backend.clone() {
                    backend.request_repaint();
                }
            }
            again
        });
    }

    event_loop.handle().insert_source(winit_source, move |event, _, state| {
        match event {
            WinitEvent::Resized { size, scale_factor } => {
                info!(width = size.w, height = size.h, scale_factor, "窗口尺寸变化");
                let mode = Mode {
                    size,
                    refresh: 60_000,
                };
                output_for_events.change_current_state(
                    Some(mode),
                    None,
                    Some(OutputScale::Fractional(scale_factor)),
                    None,
                );
                output_for_events.set_preferred(mode);
                damage_tracker = OutputDamageTracker::from_output(&output_for_events);
                // 光标位图按新缩放重新加载，避免被拉伸变糊
                let cursor_scale = scale_factor.round().max(1.0) as i32;
                let cursor = crate::cursor::load_cursor(cursor_scale);
                state.pointer_element.set_buffer(cursor.buffer, cursor.hotspot, cursor.size);
                state.mark_dirty();
            }
            WinitEvent::Input(event) => {
                state.process_input_event(event);
            }
            WinitEvent::Redraw => {
                if !state.needs_redraw {
                    // 没有脏区域：不渲染、也不请求下一帧（空闲时 CPU ≈ 0）
                    return;
                }
                state.needs_redraw = false;
                tracing::trace!("开始渲染一帧");

                // 帧快照（`MOJIA_SNAPSHOT=<目录>`）：无头跑也能把帧落盘，
                // 判断"光标画没画、盖在谁上面、窗口在哪"不用再靠肉眼描述。
                frame_count += 1;
                if let Some(path) = crate::backend::snapshot_path(frame_count) {
                    let size = backend.borrow().window_size();
                    let snap_size = (size.w, size.h);
                    let snap = {
                        let mut backend_ref = backend.borrow_mut();
                        let bound = backend_ref.bind();
                        match bound {
                            Ok((renderer, framebuffer)) => {
                                drop(framebuffer);
                                crate::backend::snapshot_frame(
                                    renderer,
                                    state,
                                    &output_for_events,
                                    snap_size,
                                    &path,
                                )
                            }
                            Err(err) => Err(format!("绑定渲染器失败：{err}")),
                        }
                    };
                    match snap {
                        Ok(()) => tracing::info!(path = %path.display(), "快照已保存"),
                        Err(err) => tracing::warn!(%err, "快照失败"),
                    }
                    // 同一帧再用 `OutputDamageTracker`（真实屏幕走的路径）渲一张。
                    // 两张必须逐字节一致，见 scripts/render-order-check.sh。
                    let dmg_path = path.with_file_name(format!(
                        "{}-dmg.ppm",
                        path.file_stem().unwrap_or_default().to_string_lossy()
                    ));
                    let snap = {
                        let mut backend_ref = backend.borrow_mut();
                        let bound = backend_ref.bind();
                        match bound {
                            Ok((renderer, framebuffer)) => {
                                drop(framebuffer);
                                crate::backend::render_snapshot(
                                    renderer,
                                    state,
                                    &output_for_events,
                                    snap_size,
                                    &dmg_path,
                                    crate::backend::SnapshotMode::DamageTracker,
                                )
                            }
                            Err(err) => Err(format!("绑定渲染器失败：{err}")),
                        }
                    };
                    match snap {
                        Ok(()) => {
                            tracing::info!(path = %dmg_path.display(), "快照已保存(damage tracker)")
                        }
                        Err(err) => tracing::warn!(%err, "快照失败(damage tracker)"),
                    }
                }

                let size = backend.borrow().window_size();
                let scale = Scale::from(output_for_events.current_scale().fractional_scale());

                // 动画推进：结束的动画要移除；还有动画就保证下一帧继续画
                let now = std::time::Instant::now();
                let animating = state.tick_animations(now);
                let output_geo = state
                    .space
                    .output_geometry(&output_for_events)
                    .unwrap_or_else(|| {
                        smithay::utils::Rectangle::from_size(smithay::utils::Size::from((1, 1)))
                    });
                let cursor_pos = state
                    .seat
                    .get_pointer()
                    .map(|pointer| pointer.current_location())
                    .unwrap_or_default();

                // 光标元素
                let cursor_location = (cursor_pos.to_physical(scale)
                    - state.pointer_element.hotspot().to_f64())
                .to_i32_round();

                let rendered = {
                    let mut backend_ref = backend.borrow_mut();
                    let render_result = backend_ref.bind();
                    match render_result {
                        Ok((renderer, mut framebuffer)) => {
                            // 顺序即绘制顺序：吸附预览在下，光标在最上
                            let mut custom: Vec<CustomRenderElements<GlesRenderer>> = Vec::new();
                            if let Some(preview) = state.snap_preview.as_ref() {
                                let factor = scale.x;
                                let location = smithay::utils::Point::<i32, smithay::utils::Physical>::from((
                                    (preview.rect.x as f64 * factor) as i32,
                                    (preview.rect.y as f64 * factor) as i32,
                                ));
                                custom.push(CustomRenderElements::Solid(
                                    SolidColorRenderElement::from_buffer(
                                        &preview.buffer,
                                        location,
                                        scale,
                                        1.0,
                                        Kind::Unspecified,
                                    ),
                                ));
                            }
                            custom.extend(
                                state.pointer_element.render_elements(
                                    renderer,
                                    cursor_location,
                                    scale,
                                    1.0,
                                ),
                            );

                            // 自定义场景渲染：自己拼元素，支持每窗口缩放
                            let elements = crate::scene::scene_elements(
                                renderer,
                                &output_for_events,
                                output_geo,
                                scale,
                                state,
                                |window| state.window_transform(window, now),
                                custom,
                            );

                            // 熄屏（嵌套后端做不到真 DPMS）→ 纯黑
                            let clear = if state.screen_off {
                                [0.0, 0.0, 0.0, 1.0]
                            } else {
                                CLEAR_COLOR
                            };
                            damage_tracker
                                .render_output(renderer, &mut framebuffer, 0, &elements, clear)
                                .is_ok()
                        }
                        Err(err) => {
                            tracing::error!(%err, "绑定渲染器失败");
                            false
                        }
                    }
                };

                if rendered {
                    crate::scene::send_frame_callbacks(
                        state,
                        &output_for_events,
                        std::time::Instant::now(),
                    );
                    state.frames_committed += 1;
                    let submitted = {
                        let mut backend_ref = backend.borrow_mut();
                        backend_ref.submit(Some(&[Rectangle::from_size(size)]))
                    };
                    if let Err(err) = submitted {
                        tracing::error!(%err, "提交帧失败");
                        return;
                    }
                }

                // 给客户端发送 frame callback：它们的动画才推得下去
                let elapsed = state.start_time.elapsed();
                state.space.elements().for_each(|window| {
                    window.send_frame(&output_for_events, elapsed, Some(Duration::ZERO), |_, _| {
                        Some(output_for_events.clone())
                    })
                });

                // layer surface（Shell 的面板/Dock）同样需要 frame callback，
                // 否则 GTK 只在首次映射时画一帧，之后的内容更新永远不会提交。
                let layers: Vec<_> = {
                    let map = smithay::desktop::layer_map_for_output(&output_for_events);
                    map.layers().cloned().collect()
                };
                for layer in layers {
                    layer.send_frame(&output_for_events, elapsed, Some(Duration::ZERO), |_, _| {
                        Some(output_for_events.clone())
                    });
                }

                state.space.refresh();
                state.popups.cleanup();

                // 动画还在跑就排下一帧（否则这里就彻底闲下来了）
                if animating {
                    state.needs_redraw = true;
                    if let Ok(backend_ref) = backend.try_borrow() {
                        backend_ref.window().request_redraw();
                    }
                }

                let _ = state.display_handle.flush_clients();
            }
            WinitEvent::Focus(focused) => {
                if !focused {
                    // 宿主窗口失焦：释放键盘焦点，避免按键"卡"在客户端
                    state.focus_window(None);
                }
            }
            WinitEvent::CloseRequested => {
                state.loop_signal.stop();
            }
        }
    })?;

    // 需要把 output 也留给调用方（后续放 Shell 面板、给客户端 output 信息）
    warn_if_no_output(&output);

    Ok(())
}

fn warn_if_no_output(_output: &Output) {
    // 占位：多输出支持后在此处理
}
