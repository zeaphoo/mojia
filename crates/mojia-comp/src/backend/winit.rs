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

    fn capture_region(
        &self,
        state: &mut Mojia,
        region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    ) -> Result<crate::backend::CaptureFrame, String> {
        use smithay::backend::{
            allocator::Fourcc,
            renderer::{
                damage::OutputDamageTracker, element::AsRenderElements, gles::GlesTexture, Bind,
                ExportMem, Offscreen,
            },
        };

        let mut backend_ref = self
            .0
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙".to_string())?;
        let window_size = backend_ref.window_size();

        let output = state
            .space
            .outputs()
            .next()
            .cloned()
            .ok_or_else(|| "没有输出".to_string())?;
        let output_geo = state
            .space
            .output_geometry(&output)
            .ok_or_else(|| "输出没有几何".to_string())?;
        let scale = Scale::from(output.current_scale().fractional_scale().max(1.0));
        let now = std::time::Instant::now();

        // 先把光标位置算出来（截图里也带光标，和屏幕一致）
        let cursor_pos = state
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .unwrap_or_default();
        let cursor_location = (cursor_pos.to_physical(scale)
            - state.pointer_element.hotspot().to_f64())
        .to_i32_round();

        let (renderer, _framebuffer) = backend_ref
            .bind()
            .map_err(|err| format!("绑定窗口帧缓冲失败：{err}"))?;

        let mut custom: Vec<CustomRenderElements<GlesRenderer>> = Vec::new();
        custom.extend(
            state
                .pointer_element
                .render_elements(renderer, cursor_location, scale, 1.0),
        );

        let elements = crate::scene::scene_elements(
            renderer,
            &output,
            output_geo,
            scale,
            state,
            |window| state.window_transform(window, now),
            custom,
        );

        // 离屏纹理：整块输出大小
        let mut texture = <GlesRenderer as Offscreen<GlesTexture>>::create_buffer(
            renderer,
            Fourcc::Abgr8888,
            smithay::utils::Size::<i32, smithay::utils::Buffer>::from((window_size.w, window_size.h)),
        )
        .map_err(|err| format!("创建离屏纹理失败：{err}"))?;

        {
            let mut framebuffer = renderer
                .bind(&mut texture)
                .map_err(|err| format!("绑定离屏纹理失败：{err}"))?;
            let mut tracker = OutputDamageTracker::from_output(&output);
            tracker
                .render_output(renderer, &mut framebuffer, 0, &elements, CLEAR_COLOR)
                .map_err(|err| format!("渲染到离屏纹理失败：{err}"))?;
        }

        // 请求的区域（逻辑）→ 纹理坐标。
        // **y 要从底边量**：GL 纹理原点在左下，`copy_texture` 也按纹理坐标（自下而上）
        // 解释区域；只按"从上往下"的 y 去取，会取到画面另一头（踩过：
        // 窗口缩略图拿到的是一块空背景 + 一条边框线）。
        let width_px = (region.size.w as f64 * scale.x).round().max(1.0) as i32;
        let height_px = (region.size.h as f64 * scale.y).round().max(1.0) as i32;
        let x_px = (region.loc.x as f64 * scale.x).round() as i32;
        let y_top = (region.loc.y as f64 * scale.y).round() as i32;
        let y_px = window_size.h - (y_top + height_px);
        let physical = smithay::utils::Rectangle::<i32, smithay::utils::Buffer>::new(
            (x_px, y_px).into(),
            (width_px, height_px).into(),
        );

        let mapping = renderer
            .copy_texture(&texture, physical, Fourcc::Argb8888)
            .map_err(|err| format!("读回像素失败：{err}"))?;
        let source = renderer
            .map_texture(&mapping)
            .map_err(|err| format!("映射像素失败：{err}"))?;

        // **垂直翻转**：GL 纹理的原点在左下，而截图要的是"左上角是第一行"。
        // 注意这里只需要上下翻转（不是 180°）：左右顺序本来就是对的。
        let row_bytes = (physical.size.w as usize) * 4;
        let height = physical.size.h as usize;
        let mut pixels = vec![0u8; row_bytes * height];
        for y in 0..height {
            let src_row = height - 1 - y;
            let src_start = src_row * row_bytes;
            let dst_start = y * row_bytes;
            if src_start + row_bytes <= source.len() {
                pixels[dst_start..dst_start + row_bytes]
                    .copy_from_slice(&source[src_start..src_start + row_bytes]);
            }
        }

        Ok(crate::backend::CaptureFrame {
            stride: physical.size.w * 4,
            width: physical.size.w,
            height: physical.size.h,
            pixels,
        })
    }

    fn capture_region_to_dmabuf(
        &self,
        state: &mut Mojia,
        region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        dmabuf: &Dmabuf,
    ) -> Result<(), String> {
        let mut dmabuf = dmabuf.clone();
        use smithay::backend::renderer::{
            damage::OutputDamageTracker, element::AsRenderElements, Bind,
        };

        let mut backend_ref = self
            .0
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙".to_string())?;

        let output = state
            .space
            .outputs()
            .next()
            .cloned()
            .ok_or_else(|| "没有输出".to_string())?;
        let output_geo = state
            .space
            .output_geometry(&output)
            .ok_or_else(|| "输出没有几何".to_string())?;
        let scale = Scale::from(output.current_scale().fractional_scale().max(1.0));
        let now = std::time::Instant::now();

        let cursor_pos = state
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .unwrap_or_default();
        let cursor_location =
            (cursor_pos.to_physical(scale) - state.pointer_element.hotspot().to_f64()).to_i32_round();

        let (renderer, _framebuffer) = backend_ref
            .bind()
            .map_err(|err| format!("绑定窗口帧缓冲失败：{err}"))?;

        let mut custom: Vec<CustomRenderElements<GlesRenderer>> = Vec::new();
        custom.extend(
            state
                .pointer_element
                .render_elements(renderer, cursor_location, scale, 1.0),
        );
        let elements = crate::scene::scene_elements(
            renderer,
            &output,
            output_geo,
            scale,
            state,
            |window| state.window_transform(window, now),
            custom,
        );

        // dmabuf 目标：直接把整幅输出渲进去
        let mut framebuffer = renderer
            .bind(&mut dmabuf)
            .map_err(|err| format!("绑定 dmabuf 失败：{err}"))?;
        let mut tracker = OutputDamageTracker::from_output(&output);
        tracker
            .render_output(renderer, &mut framebuffer, 0, &elements, CLEAR_COLOR)
            .map_err(|err| format!("渲染到 dmabuf 失败：{err}"))?;

        let _ = region;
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

    // ---- dmabuf / EGL ----
    {
        let mut backend_ref = backend.borrow_mut();
        let renderer = backend_ref.renderer();
        let (dmabuf_state, dmabuf_global, dmabuf_feedback) =
            crate::backend::init_dmabuf(renderer, &state.display_handle);
        // 注意：wl_drm（ImportEgl::bind_wl_display）需要 smithay 的 use_system_lib 特性，
        // 且只对老 Mesa 客户端有用；现代客户端走 linux-dmabuf 即可。
        state.dmabuf_state = dmabuf_state;
        state.dmabuf_global = Some(dmabuf_global);
        state.dmabuf_feedback = dmabuf_feedback;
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

                            damage_tracker
                                .render_output(
                                    renderer,
                                    &mut framebuffer,
                                    0,
                                    &elements,
                                    CLEAR_COLOR,
                                )
                                .is_ok()
                        }
                        Err(err) => {
                            tracing::error!(%err, "绑定渲染器失败");
                            false
                        }
                    }
                };

                if rendered {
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
