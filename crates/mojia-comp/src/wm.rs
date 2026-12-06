//! 窗口管理的胶水层：把 `mojia-wm` 的纯策略作用到 smithay 的 `Space` / xdg-shell 上。
//!
//! 分层约定：
//! - `mojia-wm` 决定"应该是什么几何/状态"（纯逻辑、可单测）
//! - 这里负责"怎么让客户端和 Space 变成那样"（configure、map/unmap、焦点）

use mojia_geom::{Point as MjPoint, Rect as MjRect};
use mojia_wm::{detach_rect, detect_zone, Managed, SnapZone, WindowId, WindowKind};
use smithay::{desktop::Window, utils::IsAlive};
use tracing::{debug, info};

use crate::{convert, ipc, state::Mojia};

/// 读窗口标题与 app_id：Wayland 走 xdg_toplevel 的 user data，X11 走 XWM 的 class/title
pub fn window_title_and_app_id(window: &Window) -> (String, String) {
    use smithay::wayland::{compositor, shell::xdg::XdgToplevelSurfaceData};

    if let Some(surface) = window.x11_surface() {
        // X11 的 WM_CLASS 就相当于 Wayland 的 app_id
        return (surface.title(), surface.class());
    }

    let Some(toplevel) = window.toplevel() else {
        return (String::new(), String::new());
    };
    compositor::with_states(toplevel.wl_surface(), |states| {
        let attributes = states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .unwrap()
            .lock()
            .unwrap();
        (
            attributes.title.clone().unwrap_or_default(),
            attributes.app_id.clone().unwrap_or_default(),
        )
    })
}

/// 吸附区域的可读名字（给 Shell 用）
pub fn snap_zone_name(zone: SnapZone) -> &'static str {
    match zone {
        SnapZone::LeftHalf => "left-half",
        SnapZone::RightHalf => "right-half",
        SnapZone::TopHalf => "top-half",
        SnapZone::BottomHalf => "bottom-half",
        SnapZone::TopLeft => "top-left",
        SnapZone::TopRight => "top-right",
        SnapZone::BottomLeft => "bottom-left",
        SnapZone::BottomRight => "bottom-right",
        SnapZone::Maximized => "maximized",
    }
}

/// 被管理的窗口 = smithay 的 Window + 我们的纯数据
pub struct WindowEntry {
    pub id: WindowId,
    pub window: Window,
    pub managed: Managed,
    /// 缓存的标题，用于判断是否需要向 Shell 推送
    pub title: String,
    pub app_id: String,
    /// `ext-foreign-toplevel-list-v1` 给这个窗口分配的标识符。
    ///
    /// 外部工具（以及我们自己的 Shell 缩略图）通过它来指认"要截哪个窗口"：
    /// `ext-image-copy-capture` 的 toplevel source 就是按这个标识符找窗口的。
    pub foreign_identifier: String,
    /// foreign-toplevel 的句柄（标题/状态变化要通知客户端）
    pub foreign_handle: Option<smithay::wayland::foreign_toplevel_list::ForeignToplevelHandle>,
}

impl Mojia {
    // ---------------------------------------------------------------- 查询

    pub fn entry(&self, id: WindowId) -> Option<&WindowEntry> {
        self.windows.iter().find(|entry| entry.id == id)
    }

    pub fn entry_mut(&mut self, id: WindowId) -> Option<&mut WindowEntry> {
        self.windows.iter_mut().find(|entry| entry.id == id)
    }

    pub fn id_of(&self, window: &Window) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|entry| &entry.window == window)
            .map(|entry| entry.id)
    }

    /// 按 foreign-toplevel 标识符找窗口（`ext-image-copy-capture` 的 toplevel source 用）
    pub fn window_by_foreign_identifier(&self, identifier: &str) -> Option<Window> {
        self.windows
            .iter()
            .find(|entry| entry.foreign_identifier == identifier)
            .map(|entry| entry.window.clone())
    }

    pub fn window_of(&self, id: WindowId) -> Option<Window> {
        self.entry(id).map(|entry| entry.window.clone())
    }

    fn visible_on(&self, workspace: usize) -> Vec<WindowId> {
        self.windows
            .iter()
            .filter(|entry| entry.managed.workspace == workspace)
            .map(|entry| entry.id)
            .collect()
    }

    // ---------------------------------------------------------------- 生命周期

    /// 新窗口：分配 id、落到当前工作区、cascade 摆放、聚焦
    pub fn register_window(&mut self, window: Window) {
        let id = self.next_window_id;
        self.next_window_id += 1;

        let workspace = self.workspaces.active();
        let loc = self.next_cascade_location();
        let geometry = window.geometry();
        // 客户端还没提交 buffer 时 geometry 是 1x1（xdg-shell 的规矩：它对浮点窗口
        // 会自己选尺寸，但那要等我们先发初始 configure）。用 1x1 当矩形，
        // 窗口会被摆成屏幕上一个"点"（实测过）。这里退回到估算尺寸。
        let size = mojia_geom::Size::new(geometry.size.w.max(1), geometry.size.h.max(1));
        let size = if size.w <= 1 || size.h <= 1 {
            mojia_geom::Size::new(900, 640)
        } else {
            size
        };
        let rect = MjRect::new(loc.x, loc.y, size.w, size.h);

        debug!(id, workspace, %rect, "注册窗口");

        // **立刻发初始 configure**，别等客户端 commit 再补。
        //
        // xdg-shell 要求合成器尽快发第一个 configure；以前是在 `handle_commit` 里
        // "客户端第一次 commit 时补发"，而那个函数靠 `space.elements()` 找窗口——
        // 窗口恰好被 `apply_workspace_visibility` 临时 unmap 时找不到，configure 就
        // 永远不发，客户端一直等、永远是 1x1 的"点"（DRM 上就是这么撞上的）。
        if let Some(toplevel) = window.toplevel() {
            if !toplevel.is_initial_configure_sent() {
                toplevel.send_configure();
                tracing::debug!(id, "已发初始 configure");
            }
        }

        let (title, app_id) = window_title_and_app_id(&window);
        // foreign-toplevel 句柄：外部工具用它的 identifier 指认窗口
        let foreign_handle = self
            .foreign_toplevel_list
            .as_mut()
            .map(|list| list.new_toplevel::<Self>(&title, &app_id));
        let foreign_identifier = foreign_handle
            .as_ref()
            .map(|handle| handle.identifier())
            .unwrap_or_default();
        if let Some(handle) = foreign_handle.as_ref() {
            handle.send_title(&title);
            handle.send_app_id(&app_id);
            handle.send_done();
        }
        self.windows.push(WindowEntry {
            id,
            window: window.clone(),
            managed: Managed::new(id, workspace, rect),
            title,
            app_id,
            foreign_identifier,
            foreign_handle,
        });
        self.space.map_element(window.clone(), loc, true);
        self.focus_stack.focus(id);

        // 打开动画：从 92% 大小（以中心为原点）放大到真实大小
        let shrink = 0.92;
        let inset_w = (rect.w as f64 * (1.0 - shrink) / 2.0).round() as i32;
        let inset_h = (rect.h as f64 * (1.0 - shrink) / 2.0).round() as i32;
        let from = MjRect::new(
            rect.x + inset_w,
            rect.y + inset_h,
            (rect.w - inset_w * 2).max(1),
            (rect.h - inset_h * 2).max(1),
        );
        self.window_anims.insert(
            id,
            crate::state::RectAnim {
                start: std::time::Instant::now(),
                duration: std::time::Duration::from_millis(170),
                from,
                to: rect,
                commit_geometry: false,
            },
        );
        self.normalize_workspaces();
        self.focus_window(Some(window));
    }

    /// 同步窗口存活状态（客户端销毁 surface 不会触发 commit）
    pub fn sync_windows(&mut self) -> bool {
        let dead: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|entry| !entry.window.alive())
            .map(|entry| entry.id)
            .collect();

        if !dead.is_empty() {
            debug!(count = dead.len(), "窗口已销毁");
            // 关掉 foreign-toplevel 句柄，并通知盯着这些窗口的 capture session
            let closing: Vec<(String, Option<smithay::wayland::foreign_toplevel_list::ForeignToplevelHandle>)> =
                self.windows
                    .iter()
                    .filter(|entry| dead.contains(&entry.id))
                    .map(|entry| (entry.foreign_identifier.clone(), entry.foreign_handle.clone()))
                    .collect();
            for (identifier, handle) in closing {
                if let Some(handle) = handle {
                    handle.send_closed();
                }
                if !identifier.is_empty() {
                    self.capture_sessions.retain(|(id, session)| {
                        if *id != identifier {
                            return true;
                        }
                        session.stopped();
                        false
                    });
                }
            }
            self.windows.retain(|entry| entry.window.alive());
            for id in &dead {
                self.focus_stack.remove(*id);
            }
            self.normalize_workspaces();

            // 焦点窗口没了：把键盘焦点交给当前工作区 MRU 的下一个窗口
            let focus_alive = self
                .seat
                .get_keyboard()
                .and_then(|keyboard| keyboard.current_focus())
                .map(|surface| surface.alive())
                .unwrap_or(false);
            if !focus_alive && !self.windows.is_empty() {
                self.apply_workspace_visibility();
                self.focus_top_of_active_workspace();
            }
        }

        // popup 已经关掉的话，别继续认为它有 grab
        if let Some(popup) = self.active_popup.as_ref() {
            if !popup.wl_surface().alive() {
                self.active_popup = None;
            }
        }

        self.sync_components();

        let before = self.space.elements().count();
        self.space.refresh();
        self.popups.cleanup();
        let changed = self.space.elements().count() != before || !dead.is_empty();
        if changed {
            self.mark_dirty();
            self.publish_state();
        }
        changed
    }

    /// 客户端提交了新内容：浮动窗口跟随客户端的尺寸
    pub fn on_window_commit(&mut self, window: &Window) {
        let Some(id) = self.id_of(window) else {
            return;
        };
        let size = convert::size_to_mj(window.geometry().size);
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        let (title, app_id) = window_title_and_app_id(window);
        let mut title_changed = false;
        let mut notify_foreign = false;
        if let Some(entry) = self.entry_mut(id) {
            entry.managed.set_client_size(size);
            if entry.title != title || entry.app_id != app_id {
                entry.title = title;
                entry.app_id = app_id;
                title_changed = true;
                notify_foreign = true;
            }
        }
        if notify_foreign {
            if let Some(entry) = self.entry(id) {
                if let Some(handle) = entry.foreign_handle.as_ref() {
                    handle.send_title(&entry.title);
                    handle.send_app_id(&entry.app_id);
                    handle.send_done();
                }
            }
        }
        if title_changed {
            self.publish_state();
        }
    }

    // ---------------------------------------------------------------- 几何

    pub fn configure_size(&mut self, window: &Window, rect: MjRect) {
        if let Some(toplevel) = window.toplevel() {
            let size = convert::size_from_mj(rect.size());
            toplevel.with_pending_state(|state| {
                state.size = Some(size);
            });
            toplevel.send_pending_configure();
        } else if let Some(surface) = window.x11_surface() {
            // X11 的尺寸/位置都得显式下发（rootless 模式下没有别的途径）
            if let Err(err) = surface.configure(Some(convert::rect_from_mj(rect))) {
                tracing::warn!(%err, "配置 X11 窗口失败");
            }
        }
    }

    /// 把 `managed.rect` 应用到 Space（必要时 configure 尺寸）
    pub fn apply_geometry(&mut self, id: WindowId) {
        let Some((window, rect, kind)) = self
            .entry(id)
            .map(|entry| (entry.window.clone(), entry.managed.rect, entry.managed.kind))
        else {
            return;
        };

        // X11 窗口（浮动）也要下发 configure：位置是我们决定的
        if kind != WindowKind::Floating || window.x11_surface().is_some() {
            self.configure_size(&window, rect);
        }
        self.space
            .map_element(window, convert::point_from_mj(rect.loc()), false);
        self.mark_dirty();
    }

    // ---------------------------------------------------------------- 吸附

    pub fn snap_window(&mut self, id: WindowId, zone: SnapZone) {
        // 用**这个窗口所在那块屏**的工作区（扣掉面板/Dock 的独占区）。
        // 以前这里一律用主输出：多屏时在二号屏上最大化，窗口会跳到一号屏。
        let own_rect = self.entry(id).map(|entry| entry.managed.rect).unwrap_or_default();
        let mut output = self.output_area_for(own_rect);

        // X11 窗口的标题栏是我们画的（在客户区上方）：吸附时给它留出这一条，
        // 否则最大化后标题栏会跑到工作区外面、看不见也点不到。
        let is_x11 = self
            .entry(id)
            .map(|entry| entry.window.x11_surface().is_some())
            .unwrap_or(false);
        if is_x11 {
            output.y += crate::decorations::HEADER_HEIGHT;
            output.h = (output.h - crate::decorations::HEADER_HEIGHT).max(1);
        }

        let from = {
            let Some(entry) = self.entry_mut(id) else {
                return;
            };
            let from = entry.managed.rect;
            entry.managed.apply_snap(zone, output);
            from
        };
        let to = match self.entry(id).map(|entry| entry.managed.rect) {
            Some(rect) => rect,
            None => return,
        };

        // 尺寸动画：动画期间客户端保持原尺寸，只把纹理缩放到目标矩形；
        // 动画结束才真正 configure（见 tick_animations 的 commit_geometry）
        self.window_anims.insert(
            id,
            crate::state::RectAnim {
                start: std::time::Instant::now(),
                duration: std::time::Duration::from_millis(180),
                from,
                to,
                commit_geometry: true,
            },
        );
        self.mark_dirty();
        self.focus_window(self.window_of(id));
        self.publish_state();
    }

    /// 最小化 / 还原。
    ///
    /// 最小化只是"从 Space 里摘下来"（不再渲染、不再命中测试），窗口对象和
    /// `Managed` 状态都保留 —— 所以还原后仍然是原来的吸附几何、原来的工作区。
    /// 焦点会按 MRU 顺序交给下一个窗口；没有别的窗口就交给顶栏（焦点置空）。
    pub fn toggle_minimize(&mut self, id: WindowId) {
        let Some(window) = self.window_of(id) else {
            return;
        };
        let minimized = self
            .entry(id)
            .map(|entry| entry.managed.minimized)
            .unwrap_or(false);

        if let Some(entry) = self.entry_mut(id) {
            entry.managed.minimized = !minimized;
        }

        if minimized {
            // 还原：放回当前工作区（如果它属于别的区，先切过去）
            if let Some(entry) = self.entry(id) {
                let workspace = entry.managed.workspace;
                if workspace != self.workspaces.active() {
                    self.switch_workspace(workspace);
                }
            }
            if let Some(entry) = self.entry(id) {
                let loc = convert::point_from_mj(entry.managed.rect.loc());
                self.space.map_element(entry.window.clone(), loc, false);
            }
            self.focus_window(Some(window));
            tracing::debug!(id, "还原窗口");
        } else {
            self.space.unmap_elem(&window);
            // 焦点交给 MRU 的下一个（不含自己）
            let next = self
                .mru_windows()
                .into_iter()
                .find(|candidate| *candidate != id)
                .and_then(|next| self.window_of(next));
            self.focus_window(next);
            tracing::debug!(id, "最小化窗口");
        }
        self.mark_dirty();
        self.publish_state();
    }

    pub fn snap_focused(&mut self, zone: SnapZone) {
        if let Some(id) = self.focused_id() {
            self.snap_window(id, zone);
        }
    }

    pub fn unsnap_window(&mut self, id: WindowId) {
        let from = match self.entry(id).map(|entry| entry.managed.rect) {
            Some(rect) => rect,
            None => return,
        };
        let Some(restored) = self.entry_mut(id).map(|entry| entry.managed.detach()) else {
            return;
        };

        self.window_anims.insert(
            id,
            crate::state::RectAnim {
                start: std::time::Instant::now(),
                duration: std::time::Duration::from_millis(180),
                from,
                to: restored,
                commit_geometry: true,
            },
        );
        self.mark_dirty();
        self.publish_state();
    }

    pub fn unsnap_focused(&mut self) {
        if let Some(id) = self.focused_id() {
            self.unsnap_window(id);
        }
    }

    // ---------------------------------------------------------------- 工作区

    /// 动态工作区：末尾保留一个空工作区，回收尾部空工作区
    pub fn normalize_workspaces(&mut self) {
        let before = self.workspaces.active();
        let last_occupied = self
            .windows
            .iter()
            .map(|entry| entry.managed.workspace)
            .max();
        self.workspaces.normalize(last_occupied);
        if self.workspaces.active() != before {
            // 夹紧导致当前工作区变化时要重算可见性
            self.apply_workspace_visibility();
        }
    }

    pub fn switch_workspace(&mut self, index: usize) {
        let from = self.workspaces.active();
        if !self.workspaces.switch_to(index) {
            return;
        }
        // info：低频事件，且 report 用它和 Shell 的"点击工作区指示"算延迟
        info!(from, to = index, "切换工作区");
        let started = std::time::Instant::now();
        self.apply_workspace_visibility();
        self.focus_top_of_active_workspace();
        let cost = started.elapsed();
        if cost.as_millis() > 20 {
            tracing::warn!(cost_ms = cost.as_millis() as u64, "切换工作区很慢（合成器侧）");
        }
    }

    pub fn cycle_workspace(&mut self, forward: bool) {
        if forward {
            self.workspaces.switch_next();
        } else {
            self.workspaces.switch_prev();
        }
        let active = self.workspaces.active();
        debug!(to = active, "循环切换工作区");
        self.apply_workspace_visibility();
        self.focus_top_of_active_workspace();
    }

    /// 把焦点窗口移到指定工作区并跟过去（GNOME 的 Mod+Shift+N）
    pub fn move_focused_to_workspace(&mut self, index: usize) {
        let Some(id) = self.focused_id() else {
            return;
        };
        let index = self.workspaces.ensure(index);
        if let Some(entry) = self.entry_mut(id) {
            entry.managed.workspace = index;
        }
        self.normalize_workspaces();
        self.workspaces.switch_to(index);
        self.apply_workspace_visibility();
        debug!(id, to = index, "把窗口移到工作区");
        self.focus_window(self.window_of(id));
    }

    /// 只让当前工作区的窗口留在 Space 里
    fn apply_workspace_visibility(&mut self) {
        let active = self.workspaces.active();

        let mut to_unmap = Vec::new();
        let mut to_map = Vec::new();
        for entry in &self.windows {
            let on_active = entry.managed.workspace == active && !entry.managed.minimized;
            let mapped = self.space.element_location(&entry.window).is_some();
            match (on_active, mapped) {
                (true, false) => to_map.push((
                    entry.window.clone(),
                    convert::point_from_mj(entry.managed.rect.loc()),
                )),
                (false, true) => to_unmap.push(entry.window.clone()),
                _ => {}
            }
        }

        for window in to_unmap {
            self.space.unmap_elem(&window);
        }
        for (window, loc) in to_map {
            self.space.map_element(window, loc, false);
        }
        self.mark_dirty();
        self.publish_state();
    }

    fn focus_top_of_active_workspace(&mut self) {
        let active = self.workspaces.active();
        let visible = self.visible_on(active);
        let target = self
            .focus_stack
            .most_recent_where(|id| visible.contains(&id))
            .or_else(|| visible.first().copied());
        self.focus_window(target.and_then(|id| self.window_of(id)));
        self.mark_dirty();
    }

    // ---------------------------------------------------------------- 焦点

    /// Mod+Tab：按 MRU 顺序切换（只切当前工作区的窗口）
    pub fn focus_mru(&mut self, forward: bool) {
        let active = self.workspaces.active();
        let visible = self.visible_on(active);
        tracing::debug!(forward, ?visible, stack = ?self.focus_stack, "MRU 切换");
        if visible.len() < 2 {
            return;
        }
        if let Some(id) = self.focus_stack.cycle(forward, |id| visible.contains(&id)) {
            tracing::debug!(id, "MRU 选中");
            self.focus_window(self.window_of(id));
        }
    }

    // ---------------------------------------------------------------- 拖动

    /// 开始拖动窗口：若窗口处于吸附/最大化状态，先"脱开"到原来的尺寸。
    ///
    /// 返回拖动开始时的窗口位置（grab 用它做基准）。
    pub fn begin_window_move(&mut self, window: &Window, cursor: MjPoint) -> Option<MjPoint> {
        let id = self.id_of(window)?;
        let (rect, kind, restore) = self.entry(id).map(|entry| {
            (
                entry.managed.rect,
                entry.managed.kind,
                entry.managed.restore,
            )
        })?;

        if kind == WindowKind::Floating {
            return Some(rect.loc());
        }

        let restore = restore.unwrap_or(rect);
        let detached = detach_rect(rect, restore, cursor);

        if let Some(entry) = self.entry_mut(id) {
            entry.managed.kind = WindowKind::Floating;
            entry.managed.restore = None;
            entry.managed.rect = detached;
        }

        // 尺寸先恢复成原来的（一次 configure），位置跟手
        self.configure_size(window, detached);
        self.space
            .map_element(window.clone(), convert::point_from_mj(detached.loc()), true);
        self.mark_dirty();

        Some(detached.loc())
    }

    /// 拖动过程中更新吸附预览（返回当前吸附区域）
    pub fn update_snap_preview(&mut self, cursor: MjPoint) -> Option<SnapZone> {
        let output = self.output_rect();
        match detect_zone(cursor, output) {
            Some(zone) => {
                let rect = zone.rect(output);
                let unchanged = self
                    .snap_preview
                    .as_ref()
                    .map(|preview| (preview.zone, preview.rect))
                    == Some((zone, rect));
                if !unchanged {
                    let size = convert::size_from_mj(rect.size());
                    match self.snap_preview.as_mut() {
                        Some(preview) => {
                            preview.zone = zone;
                            preview.rect = rect;
                            preview.buffer.update(size, crate::state::SNAP_PREVIEW_COLOR);
                        }
                        None => {
                            self.snap_preview = Some(crate::state::SnapPreview {
                                zone,
                                rect,
                                buffer: smithay::backend::renderer::element::solid::SolidColorBuffer::new(
                                    size,
                                    crate::state::SNAP_PREVIEW_COLOR,
                                ),
                            });
                        }
                    }
                    self.mark_dirty();
                }
                Some(zone)
            }
            None => {
                self.clear_snap_preview();
                None
            }
        }
    }

    /// 清除吸附预览，返回被清除的区域（拖动结束时用来决定要不要吸附）
    pub fn clear_snap_preview(&mut self) -> Option<SnapZone> {
        let zone = self.snap_preview.take().map(|preview| preview.zone);
        if zone.is_some() {
            self.mark_dirty();
        }
        zone
    }
}

impl Mojia {
    // ---------------------------------------------------------------- 工作区几何

    /// 每个输出各自的工作区 = 输出几何 − 该输出上 layer surface 的独占区 − 组件独占区。
    ///
    /// **多输出的地基**。以前只有 `work_area()`（取第一个输出），于是：
    /// 插第二块屏只能镜像（因为"窗口该去哪个工作区"没有答案）。
    ///
    /// 返回的顺序就是 `space.outputs()` 的顺序（第一个是主输出）。
    pub fn output_areas(&self) -> Vec<(smithay::output::Output, MjRect)> {
        use smithay::desktop::layer_map_for_output;

        self.space
            .outputs()
            .filter_map(|output| {
                let geometry = self.space.output_geometry(output)?;
                // 注意：`non_exclusive_zone` 是**相对输出**的坐标
                let zone = layer_map_for_output(output).non_exclusive_zone();

                // 这块屏上有没有自己的面板/Dock（Shell 会按显示器各建一个面板；
                // Dock 只建在主输出上）。按屏算，别拿一号屏的高度去顶二号屏。
                let full = output.name();
                let name = crate::components::connector_name(&full).to_string();
                let (top, bottom) = self.component_reserved_on(Some(&name));

                let mut y = geometry.loc.y + zone.loc.y;
                let mut h = zone.size.h.max(1);
                y += top;
                h -= top + bottom;
                let x = geometry.loc.x + zone.loc.x;
                let w = zone.size.w.max(1);
                Some((output.clone(), MjRect::new(x, y, w, h.max(1))))
            })
            .collect()
    }

    /// 工作区（**主输出**）。布局类代码（面板/Dock 放哪）用它。
    pub fn work_area(&self) -> MjRect {
        self.output_areas()
            .first()
            .map(|(_, area)| *area)
            .unwrap_or_else(|| MjRect::new(0, 0, 1280, 800))
    }

    /// 一个窗口（用它当前的矩形）该落进哪块屏的工作区。
    ///
    /// 规则：**交集面积最大**的那块；都不相交（窗口正在两块屏之间移动）时用
    /// 指针所在的那块；指针也没有就退回主输出。
    pub fn output_area_for(&self, rect: MjRect) -> MjRect {
        let areas: Vec<MjRect> = self.output_areas().into_iter().map(|(_, area)| area).collect();
        let pointer = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .map(|point| (point.x.round() as i32, point.y.round() as i32));
        pick_output_area(&areas, rect, pointer).unwrap_or_else(|| self.work_area())
    }

    /// layer surface 的独占区变了（面板显示/隐藏、Dock 出现）→ 重排吸附/最大化窗口
    ///
    /// 注意：这里必须先调用 `LayerMap::arrange()`，它会根据客户端提交的
    /// anchor/exclusive_zone 算出新的几何并**下发 configure**；
    /// 只读 `non_exclusive_zone()` 的话客户端永远拿不到尺寸、也就永远不会出图。
    pub fn refresh_work_area(&mut self) {
        use smithay::desktop::layer_map_for_output;

        let output = self.space.outputs().next().cloned();
        if let Some(output) = output {
            let changed = {
                let mut map = layer_map_for_output(&output);
                let changed = map.arrange();
                for layer in map.layers() {
                    let state = layer.cached_state();
                    tracing::trace!(
                        namespace = layer.namespace(),
                        geometry = ?map.layer_geometry(layer),
                        requested = ?state.size,
                        anchors = ?state.anchor,
                        exclusive = ?state.exclusive_zone,
                        "layer 布局"
                    );
                }
                changed
            };
            if changed {
                self.mark_dirty();
            }
        }

        // 每个窗口按**它自己那块屏**的工作区重算：多屏时二号屏上的最大化窗口
        // 不该跑到一号屏去。先收集（要 &self 才能查屏），再改。
        let affected: Vec<(WindowId, MjRect)> = self
            .windows
            .iter()
            .filter(|entry| !entry.managed.is_floating())
            .map(|entry| (entry.id, self.output_area_for(entry.managed.rect)))
            .collect();

        for (id, area) in affected {
            if let Some(entry) = self.entry_mut(id) {
                entry.managed.rect = match entry.managed.kind {
                    WindowKind::Snapped(zone) => zone.rect(area),
                    WindowKind::Fullscreen => area,
                    WindowKind::Floating => continue,
                };
            }
            self.apply_geometry(id);
        }
    }

    // ---------------------------------------------------------------- Shell 控制面

    /// 生成给 Shell 的状态快照
    pub fn snapshot(&self) -> ipc::Snapshot {
        let workspace = self.workspaces.active();
        let focused = self.focused_id();

        let windows = self
            .windows
            .iter()
            .map(|entry| ipc::WindowInfo {
                id: entry.id,
                app_id: entry.app_id.clone(),
                title: entry.title.clone(),
                workspace: entry.managed.workspace,
                focused: Some(entry.id) == focused,
                snapped: match entry.managed.kind {
                    WindowKind::Floating => None,
                    WindowKind::Snapped(zone) => Some(snap_zone_name(zone).to_string()),
                    WindowKind::Fullscreen => Some("fullscreen".to_string()),
                },
                x: frame_rect(entry).x,
                y: frame_rect(entry).y,
                width: frame_rect(entry).w,
                height: frame_rect(entry).h,
                foreign_identifier: entry.foreign_identifier.clone(),
            })
            .collect();

        ipc::Snapshot {
            windows,
            workspace,
            workspace_count: self.workspaces.count(),
            mod_key: self.mod_key.label().to_ascii_lowercase(),
        }
    }

    pub fn publish_state(&mut self) {
        let snapshot = self.snapshot();
        tracing::debug!(
            windows = snapshot.windows.len(),
            detail = ?snapshot
                .windows
                .iter()
                .map(|window| (window.id, window.app_id.as_str(), window.title.as_str()))
                .collect::<Vec<_>>(),
            "publish_state"
        );
        if let Some(control) = &self.control {
            control.publish(&snapshot);
        }

        // 窗口集合/工作区变了 → Dock 可能要让位（或不必再让位）
        self.update_dock_autohide();
    }

    /// 关闭当前有 grab 的 popup（Esc 的行为）。
    ///
    /// `dismiss_popup` 会给客户端发 `popup_done`，客户端据此关掉菜单；
    /// 之后必须把 keyboard/pointer grab 一起放掉，否则输入会被继续吞掉。
    pub fn dismiss_active_popup(&mut self) {
        let Some(popup) = self.active_popup.take() else {
            return;
        };

        if let Ok(root) = smithay::desktop::find_popup_root_surface(&popup) {
            if let Err(err) = smithay::desktop::PopupManager::dismiss_popup(&root, &popup) {
                tracing::debug!(%err, "dismiss popup 失败");
            }
        }

        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
        }
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, serial, 0);
        }

        self.popups.cleanup();
        self.mark_dirty();
    }

    /// 处理 Shell 发来的请求
    /// 媒体键交给 Shell（它负责调音量 + 画 OSD）。合成器不碰音频。
    pub fn send_media_key(&mut self, key: &'static str) {
        if let Some(control) = self.control.as_ref() {
            control.publish_media_key(key);
        }
    }

    pub fn handle_control_request(&mut self, request: ipc::Request) {
        match request {
            ipc::Request::Activate { id } => {
                if let Some(window) = self.window_of(id) {
                    // 窗口可能在别的工作区：先切过去
                    if let Some(entry) = self.entry(id) {
                        let workspace = entry.managed.workspace;
                        if workspace != self.workspaces.active() {
                            self.switch_workspace(workspace);
                        }
                    }
                    self.focus_window(Some(window));
                }
            }
            ipc::Request::ToggleMinimize { id } => self.toggle_minimize(id),
            ipc::Request::Close { id } => {
                if let Some(window) = self.window_of(id) {
                    crate::state::close_window(&window);
                }
            }
            ipc::Request::SwitchWorkspace { index } => self.switch_workspace(index),
            ipc::Request::CycleWindow { forward } => self.focus_mru(forward),
            ipc::Request::CloseOverview => {
                if self.overview_open {
                    self.toggle_overview();
                }
            }
            ipc::Request::SetDockAutohide { mode } => {
                match crate::components::DockAutohide::parse(&mode) {
                    Some(policy) => {
                        self.dock_autohide = policy;
                        tracing::info!(mode, "Dock 自动隐藏策略已设置");
                        self.update_dock_autohide();
                    }
                    None => tracing::warn!(mode, "忽略未知的 Dock 自动隐藏策略"),
                }
            }
            ipc::Request::SetKeybindings { bindings } => {
                let items: Vec<(String, Vec<String>)> =
                    bindings.into_iter().map(|binding| (binding.action, binding.accels)).collect();
                let (keymap, rejected) =
                    crate::keymap::Keymap::from_wire(&items, self.mod_key.super_as());
                for reason in rejected {
                    tracing::warn!(reason, "快捷键未应用");
                }
                tracing::info!(bindings = keymap.len(), "快捷键表已更新");
                self.keymap = keymap;
            }
            ipc::Request::SetIdleTimeout { seconds } => {
                self.idle_timeout = if seconds == 0 {
                    None
                } else {
                    Some(std::time::Duration::from_secs(seconds as u64))
                };
                tracing::info!(seconds, "空闲自动锁定时间已设置");
            }
            ipc::Request::SetNightLight { temperature } => {
                self.night_light = temperature;
                // gamma LUT 要重写（DRM 后端），叠加那层由 scene 按 night_light_gamma 决定
                self.gamma_dirty = true;
                tracing::info!(temperature, "夜灯色温已设置");
                // 色温是纯视觉状态：必须显式要求重绘，否则要等到下一次输入才变
                self.mark_dirty();
                self.publish_state();
            }
            ipc::Request::SetPointerSettings { mouse, touchpad } => {
                self.pointer_settings = mouse;
                self.touchpad_settings = touchpad;
                self.apply_pointer_settings();
                self.publish_state();
            }
            ipc::Request::SetWorkspaces { dynamic, count } => {
                let fixed = (!dynamic).then_some(count);
                self.workspaces.set_fixed(fixed);
                self.normalize_workspaces();
                tracing::info!(dynamic, count, total = self.workspaces.count(), "工作区模式已设置");
                self.publish_state();
            }
            ipc::Request::SetScreenBlank { seconds } => {
                self.screen_blank_delay = (seconds > 0).then_some(seconds);
                tracing::info!(seconds, "熄屏超时已设置");
                if self.screen_blank_delay.is_none() && self.screen_off {
                    self.set_screen_off(false);
                }
            }
            ipc::Request::SetDisplayConfig { outputs } => {
                self.apply_display_config(&outputs);
            }
            ipc::Request::Lock => self.set_locked(true),
            ipc::Request::Unlock => self.set_locked(false),
            ipc::Request::Ping => {}
        }
    }

    /// 指针下的 X11 标题栏（顶层的优先），以及命中的部位。
    ///
    /// 标题栏不是任何客户端表面，`space.element_under` 找不到它，
    /// 所以命中测试要自己做：按叠放顺序从上往下，逐个窗口看它的标题栏矩形。
    pub fn header_under(
        &self,
        pos: MjPoint,
    ) -> Option<(Window, crate::decorations::HeaderHit)> {
        let active = self.workspaces.active();
        for window in self.space.elements().rev() {
            let Some(id) = self.id_of(window) else {
                continue;
            };
            let Some(entry) = self.entry(id) else {
                continue;
            };
            if entry.managed.workspace != active
                || !entry.managed.is_floating()
                    && entry.managed.workspace != active
            {
                // 只为当前工作区服务（别的区本来就不显示）
            }
            if !crate::decorations::needs_decoration(self, window) {
                continue;
            }
            let Some(location) = self.space.element_location(window) else {
                continue;
            };
            let client = MjRect::new(
                location.x,
                location.y,
                window.geometry().size.w.max(1),
                window.geometry().size.h.max(1),
            );
            tracing::debug!(?pos, ?client, header = ?crate::decorations::X11Frame::header_rect(client), "标题栏命中测试");
            if let Some(hit) = crate::decorations::X11Frame::hit(client, pos) {
                tracing::debug!(?hit, "命中标题栏");
                return Some((window.clone(), hit));
            }
        }
        None
    }

    /// 指针下的 X11 装饰：按钮 / 边框缩放 / 标题栏拖动。
    ///
    /// 优先级：**按钮 > 边框 > 拖动**。关闭按钮贴着右上角，如果让 6px 的缩放带
    /// 先命中，那它就永远点不到。
    pub fn decoration_under(&self, pos: MjPoint) -> Option<DecorationHit> {
        use crate::decorations::{HeaderHit, X11Frame};

        for window in self.space.elements().rev() {
            if !crate::decorations::needs_decoration(self, window) {
                continue;
            }
            let Some(location) = self.space.element_location(window) else {
                continue;
            };
            let client = MjRect::new(
                location.x,
                location.y,
                window.geometry().size.w.max(1),
                window.geometry().size.h.max(1),
            );
            if !X11Frame::frame_rect(client).contains(pos) {
                continue;
            }
            if let Some(hit) = X11Frame::hit(client, pos) {
                if matches!(hit, HeaderHit::Close | HeaderHit::Maximize) {
                    return Some(DecorationHit::Button(window.clone(), hit));
                }
            }
            if let Some(edge) = X11Frame::resize_hit(client, pos) {
                return Some(DecorationHit::Resize(window.clone(), edge));
            }
            if X11Frame::hit(client, pos).is_some() {
                return Some(DecorationHit::Drag(window.clone()));
            }
        }
        None
    }

    /// 鼠标悬停到标题栏时更新高亮（返回是否需要重绘）
    pub fn update_header_hover(&mut self, pos: MjPoint) -> bool {
        let hovered = self.header_under(pos);
        let mut changed = false;
        let windows: Vec<Window> = self.space.elements().cloned().collect();
        for window in windows {
            let hit = hovered
                .as_ref()
                .filter(|(target, _)| target == &window)
                .map(|(_, hit)| *hit);
            // 没有标题栏的窗口不会有这个 user_data，直接跳过
            if window
                .user_data()
                .get::<std::cell::RefCell<crate::decorations::X11Frame>>()
                .is_none()
            {
                continue;
            }
            changed |= crate::decorations::X11Frame::of(&window).set_hover(hit);
        }
        changed
    }

    /// 边框被拖动：开始缩放（X11 走自己的 grab，Wayland 的 resize grab 用不了）
    pub fn start_x11_resize(
        &mut self,
        window: &Window,
        edge: crate::grabs::resize_grab::ResizeEdge,
        button: u32,
        start_location: smithay::utils::Point<f64, smithay::utils::Logical>,
        serial: smithay::utils::Serial,
    ) {
        let Some(rect) = self
            .id_of(window)
            .and_then(|id| self.entry(id))
            .map(|entry| entry.managed.rect)
        else {
            return;
        };
        tracing::debug!(?edge, ?rect, "开始 X11 边框缩放");
        self.focus_window(Some(window.clone()));
        let start_data = smithay::input::pointer::GrabStartData {
            focus: None,
            button,
            location: start_location,
        };
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.set_grab(
                self,
                crate::grabs::X11ResizeGrab::start(
                    start_data,
                    window.clone(),
                    edge,
                    convert::rect_from_mj(rect),
                ),
                serial,
                smithay::input::pointer::Focus::Clear,
            );
        }
        self.mark_dirty();
    }

    /// 标题栏被点击：关闭 / 最大化切换 / 开始拖动
    pub fn handle_header_click(
        &mut self,
        window: &Window,
        hit: crate::decorations::HeaderHit,
        button: u32,
        start_location: smithay::utils::Point<f64, smithay::utils::Logical>,
        serial: smithay::utils::Serial,
    ) {
        use crate::decorations::HeaderHit;

        tracing::debug!(?hit, "标题栏被点击");
        self.focus_window(Some(window.clone()));
        match hit {
            HeaderHit::Close => crate::state::close_window(window),
            HeaderHit::Maximize => {
                let Some(id) = self.id_of(window) else {
                    return;
                };
                let maximized = self
                    .entry(id)
                    .map(|entry| entry.managed.kind == mojia_wm::WindowKind::Snapped(mojia_wm::SnapZone::Maximized))
                    .unwrap_or(false);
                if maximized {
                    self.unsnap_window(id);
                } else {
                    self.snap_window(id, mojia_wm::SnapZone::Maximized);
                }
            }
            HeaderHit::Titlebar => {
                let Some(id) = self.id_of(window) else {
                    return;
                };
                let Some(location) = self.space.element_location(window) else {
                    return;
                };
                let cursor = convert::point_to_mj(start_location.to_i32_round());
                let initial = self
                    .begin_window_move(window, cursor)
                    .unwrap_or(convert::point_to_mj(location));
                let start_data = smithay::input::pointer::GrabStartData {
                    focus: None,
                    button,
                    location: start_location,
                };
                if let Some(pointer) = self.seat.get_pointer() {
                    pointer.set_grab(
                        self,
                        crate::grabs::MoveWindowGrab {
                            start_data,
                            window: window.clone(),
                            initial_window_location: convert::point_from_mj(initial),
                        },
                        serial,
                        smithay::input::pointer::Focus::Clear,
                    );
                }
                let _ = id;
            }
        }
        self.mark_dirty();
    }

    /// 按策略决定 Dock 该不该隐藏。
    ///
    /// - `Never`：永远显示
    /// - `Always`：只有指针贴到屏幕下边缘才出来（由 input.rs 负责唤出）
    /// - `Intelligent`：**有窗口压到 Dock 区域**时隐藏（最大化/全屏/拖到下方），
    ///   否则显示 —— 和 Ubuntu Dock 的手感一致
    pub fn update_dock_autohide(&mut self) {
        use crate::components::DockAutohide;

        let Some(dock) = self.dock_rect() else {
            return;
        };
        if self.dock_hidden_by_pointer {
            // 指针正停在 Dock 上（已唤出），别抢
            return;
        }

        let hidden = match self.dock_autohide {
            DockAutohide::Never => false,
            DockAutohide::Always => true,
            DockAutohide::Intelligent => {
                // Dock 区域（含下方留白）与任何可见窗口相交就要让位
                let zone = MjRect::new(dock.x, dock.y, dock.w, dock.h + crate::components::DOCK_MARGIN);
                let active = self.workspaces.active();
                self.windows.iter().any(|entry| {
                    entry.managed.workspace == active
                        && intersects(zone, entry.managed.rect)
                })
            }
        };
        self.set_dock_hidden(hidden);
    }

    /// 指针贴到屏幕下边缘：唤出 Dock（返回是否处理了这次移动）
    pub fn reveal_dock_if_needed(&mut self, pos: MjPoint) -> bool {
        use crate::components::DockAutohide;

        if self.dock_autohide == DockAutohide::Never {
            return false;
        }
        let Some(dock) = self.dock_rect() else {
            return false;
        };
        let output = self.output_rect();
        let near_bottom = pos.y >= output.y + output.h - crate::components::DOCK_REVEAL_HEIGHT;
        let over_dock = dock.contains(pos);

        // 每个指针事件都会走到这里（实测 283 条/秒），debug 级都嫌吵，降成 trace
        tracing::trace!(?pos, ?dock, %near_bottom, %over_dock, "Dock 唤出判定");
        if near_bottom || over_dock {
            self.dock_hidden_by_pointer = true;
            if self.dock_hidden() {
                self.set_dock_hidden(false);
            }
            return near_bottom;
        }

        // 指针离开 Dock（往上走了）：重新按策略判定
        if self.dock_hidden_by_pointer && !over_dock {
            self.dock_hidden_by_pointer = false;
            self.update_dock_autohide();
        }
        false
    }

    /// 空闲检测（由 main 里的 1 秒心跳调用）。
    ///
    /// 注意：**锁屏时不重新锁**，而且把计时基准推开 —— 否则用户在锁屏界面
    /// 输密码输到一半，超时到了会再"锁"一次（看起来像闪一下）。
    pub fn check_idle(&mut self) {
        // 有客户端在抑制空闲（看视频/演示/游戏）就绝不动锁屏/熄屏 —— 之前没有这条，
        // 结果"看视频看到一半被锁屏"是必然会发生的。
        if self.idle_inhibited() {
            self.last_activity = std::time::Instant::now();
            if self.screen_off {
                self.set_screen_off(false);
            }
            return;
        }

        // 锁屏时把计时基准推开：否则用户在锁屏界面输密码输到一半会再"锁"一次。
        // 但**熄屏照样要能触发** —— 锁屏后屏幕一直亮着是纯浪费电。
        if self.locked {
            let idle = self.lock_elapsed();
            self.maybe_blank(idle);
            self.last_activity = std::time::Instant::now();
            return;
        }

        let idle = self.last_activity.elapsed();
        if let Some(timeout) = self.idle_timeout {
            if idle >= timeout {
                tracing::info!(?timeout, "空闲超时，自动锁定");
                self.set_locked(true);
                // 锁屏后再走一次熄屏判定（可能两个超时是同一个值）
                self.maybe_blank(idle);
            }
        }
        self.maybe_blank(idle);
    }

    /// 空闲够久就熄屏（`screen_blank_delay` 为 `None` / 0 时什么都不做）。
    fn maybe_blank(&mut self, idle: std::time::Duration) {
        let inhibited = self.idle_inhibited();
        if !should_blank(idle, self.screen_blank_delay, inhibited, self.screen_off) {
            return;
        }
        tracing::info!(idle_secs = idle.as_secs(), "空闲超时，熄屏");
        self.set_screen_off(true);
    }

    /// 屏幕黑了多久（锁屏期间用：锁定时刻就是"最后一次活动"）
    fn lock_elapsed(&self) -> std::time::Duration {
        self.locked_since
            .map(|since| since.elapsed())
            .unwrap_or_default()
    }

    /// 熄屏 / 亮屏。**幂等**：同一个状态重复调用什么都不做。
    ///
    /// - DRM：写 connector 的 `DPMS` 属性（真的关信号）
    /// - 嵌套：做不到，只能让 scene 画黑（碰键鼠立刻恢复，本来就是测试后端）
    pub fn set_screen_off(&mut self, off: bool) {
        if self.screen_off == off {
            return;
        }
        self.screen_off = off;
        tracing::info!(off, "屏幕电源");
        if let Some(backend) = self.backend.clone() {
            backend.set_dpms(self, !off);
        }
        self.mark_dirty();
    }

    /// 心跳：每 5 秒报一次"主循环还活着吗、画面还在动吗"。
    ///
    /// 为什么需要：真机上出现过一个症状 —— 首帧之后 `frames` 不再增长，
    /// 但屏幕停在最后一帧，看起来"正常"。日志里没有任何错误，只有"帧循环在跑"
    /// 那条 60 帧/5 秒的报告不再出现。这条心跳**不管有没有渲染都打**，所以
    /// "主循环活着但画面卡住"和"主循环死了"能分开。
    /// `MOJIA_FORCE_REDRAW_MS=100`：每 100ms 无条件标脏一次（诊断用）。
    ///
    /// 用途：怀疑"客户端在等回调、但我们不叫醒它"时，用它把"合成器这边主动出帧"
    /// 这个变量固定下来 —— 如果桌面立刻活了（时钟/CPU 指示开始跳），就证明
    /// 问题在"叫醒"这一段，而不是客户端的 buffer 分配。
    pub fn force_redraw_tick(&mut self) {
        let Ok(spec) = std::env::var("MOJIA_FORCE_REDRAW_MS") else { return };
        let Ok(ms) = spec.trim().parse::<u64>() else { return };
        if ms == 0 {
            return;
        }
        static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|err| err.into_inner());
        if last.map(|at| now.duration_since(at).as_millis() as u64 >= ms).unwrap_or(true) {
            *last = Some(now);
            self.mark_dirty();
        }
    }

    pub fn heartbeat_tick(&mut self) {
        static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        let now = std::time::Instant::now();
        {
            let mut last = LAST.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(last_at) = *last {
                if now.duration_since(last_at) < std::time::Duration::from_secs(5) {
                    return;
                }
            }
            *last = Some(now);
        }
        let pending_flip = self
            .backend
            .as_ref()
            .map(|backend| backend.pending_flip())
            .unwrap_or(false);
        let mapped = self.components.iter().filter(|c| c.mapped).count();
        let panel_mapped = self
            .components
            .iter()
            .any(|c| c.role == crate::components::ShellRole::Panel && c.mapped);
        tracing::info!(
            frames = self.frames_committed,
            commits = self.client_commits,
            wakes = self.wake_count,
            // 心跳这一刻还有没有客户端在等 frame callback
            pending_frames = crate::scene::has_pending_frames(self),
            pending_flip,
            needs_redraw = self.needs_redraw,
            windows = self.windows.len(),
            components = self.components.len(),
            mapped,
            panel_mapped,
            ctl_clients = self
                .control
                .as_ref()
                .map(|control| control.client_count())
                .unwrap_or(0),
            "心跳"
        );
    }

    /// 调试钩子：`MOJIA_SCREEN_OFF_TEST=<秒>` → 到点熄屏，3 秒后自动亮回来。
    ///
    /// 为什么要它：真机验证 DPMS 得干等 `screen-blank-delay`（最短 1 分钟起步），
    /// 而且"熄屏后动鼠标能不能亮回来"这一步没人愿意被锁在外面等。有了它，
    /// `scripts/dpms-check.sh` 可以自己跑完并给结论。
    pub fn debug_dpms_tick(&mut self) {
        let Ok(spec) = std::env::var("MOJIA_SCREEN_OFF_TEST") else { return };
        if self.debug_screen_off_done {
            return;
        }
        let Ok(seconds) = spec.trim().parse::<u64>() else { return };
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let started = *START.get_or_init(std::time::Instant::now);
        let elapsed = started.elapsed();

        if !self.screen_off && elapsed >= std::time::Duration::from_secs(seconds) {
            tracing::info!("调试钩子：强制熄屏");
            self.set_screen_off(true);
            // 熄屏后把"最后一次活动"往后推，免得空闲逻辑立刻又判定一次
            self.last_activity = std::time::Instant::now();
        } else if self.screen_off && elapsed >= std::time::Duration::from_secs(seconds + 3) {
            tracing::info!("调试钩子：强制亮屏");
            self.set_screen_off(false);
            self.debug_screen_off_done = true;
            self.last_activity = std::time::Instant::now();
        }
    }

    /// 锁定 / 解锁。
    ///
    /// 锁定时只做三件事：收掉瞬态的 UI（Overview / 切换器 / 菜单 / 拖拽）、
    /// 不让键盘焦点留在普通窗口上、通知 Shell 显示锁屏界面。
    /// **窗口不 unmapped** —— 它们继续在下面渲染不到的位置待着（scene 会跳过），
    /// 解锁后原样回来，应用也不会因为失焦/重排而重新布局。
    pub fn set_locked(&mut self, locked: bool) {
        if self.locked == locked {
            return;
        }
        self.locked = locked;
        // 锁屏期间"最后活动"不是用户在打字，而是"刚锁上的那一刻"——
        // 熄屏计时从这时算起，否则锁屏后一直不黑屏。
        self.locked_since = locked.then(std::time::Instant::now);
        tracing::info!(locked, "锁定状态变化");

        if locked {
            self.dismiss_active_popup();
            if self.overview_open {
                self.toggle_overview();
            }
            self.cancel_switcher();
            self.overview_drag = None;
            // 键盘焦点交给锁屏表面（它会自己 grab 焦点）；先清掉窗口焦点
            self.focus_window(None);
        } else {
            self.set_component_activated(crate::components::ShellRole::Lock, false);
            // 解锁后按 MRU 把焦点还给窗口
            let next = self.mru_windows().first().copied();
            if let Some(window) = next.and_then(|id| self.window_of(id)) {
                self.focus_window(Some(window));
            }
        }

        if let Some(control) = &self.control {
            control.publish_lock(locked);
        }
        self.mark_dirty();
    }
}

impl Mojia {
    /// 应用 Shell 下发的**每块屏**的显示器配置。
    ///
    /// 和 `wlr-output-management` 走**同一份** `apply_output_changes`：两条入口，
    /// 一套实现。差别只有"谁说了算"——那边是客户端在协议里点名，这边是 gsettings。
    ///
    /// 一批改动一次性提交：`apply_output_changes` 的语义就是"一批一起落地"，
    /// 逐条提交会让同一块屏 modeset 两次（中间黑一下）。
    pub fn apply_display_config(&mut self, outputs: &[ipc::OutputConfig]) {
        if self.space.outputs().next().is_none() {
            tracing::warn!("还没有输出，显示器配置无处落地");
            return;
        }
        let mut changes = Vec::with_capacity(outputs.len());
        for config in outputs {
            // 连接器名（`HDMI-A-1`）→ 我们的 `Output`（`mojia-drm-HDMI-A-1`）
            let Some(output) = self
                .space
                .outputs()
                .find(|output| {
                    crate::components::same_connector(&output.name(), &config.connector)
                })
                .cloned()
            else {
                tracing::debug!(connector = %config.connector, "配置里的这块屏现在不在，跳过");
                continue;
            };
            let mode = match parse_mode_spec(&config.resolution) {
                Ok(mode) => mode,
                Err(err) => {
                    tracing::warn!(
                        connector = %config.connector,
                        spec = %config.resolution,
                        %err,
                        "分辨率写法不对，忽略这一项"
                    );
                    None
                }
            };
            changes.push(crate::backend::OutputChange {
                output_name: output.name(),
                enabled: true,
                mode,
                position: None,
                transform: Some(parse_user_transform(&config.transform)),
                scale: Some(config.scale.clamp(0.5, 4.0)),
            });
        }
        if changes.is_empty() {
            tracing::debug!("显示器配置里没有一块屏是当前存在的");
            return;
        }
        match self.apply_output_changes(&changes) {
            Ok(()) => {
                tracing::info!(outputs = changes.len(), "显示器配置已应用");
                self.publish_state();
            }
            // 失败要能看见原因：嵌套后端改不了分辨率、模式不在列表里、最后一个输出不许关……
            Err(err) => tracing::warn!(%err, "显示器配置应用失败"),
        }
    }

    /// 调试钩子：`MOJIA_SCREENSHOT_AFTER=<秒>` 到点自动发一次截图请求。
    ///
    /// 为什么需要：`<Print>` 得有人按，而无头会话（xvfb + 自动脚本）里没法按键。
    /// 有它就能把"按键 → 请求 → Shell 抓屏 → 存盘"整条链跑进回归测试。
    pub fn debug_screenshot_tick(&mut self) {
        let Ok(spec) = std::env::var("MOJIA_SCREENSHOT_AFTER") else { return };
        if self.debug_screenshot_sent {
            return;
        }
        let Ok(seconds) = spec.trim().parse::<u64>() else { return };
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let started = *START.get_or_init(std::time::Instant::now);
        if started.elapsed() < std::time::Duration::from_secs(seconds) {
            return;
        }
        self.debug_screenshot_sent = true;
        self.request_screenshot();
    }

    /// 请求 Shell 做一次交互截图。
    ///
    /// 为什么不在合成器里截：选区界面要拖、要按 Esc/回车、要存 PNG、要写剪贴板 ——
    /// 全是 GTK 的活。合成器只负责"有人按了截图键"这一个事实。
    pub fn request_screenshot(&mut self) {
        tracing::info!("截图请求：交给 Shell 做选区界面");
        if let Some(control) = &self.control {
            control.publish_screenshot();
        }
    }

    // ---------------------------------------------------------------- 窗口切换器（Alt-Tab）

    /// 当前工作区、按 MRU 顺序排列的窗口
    fn mru_windows(&self) -> Vec<WindowId> {
        let active = self.workspaces.active();
        // 最小化的窗口不参与 Alt-Tab
        let visible: Vec<WindowId> = self
            .visible_on(active)
            .into_iter()
            .filter(|id| {
                self.entry(*id)
                    .map(|entry| !entry.managed.minimized)
                    .unwrap_or(false)
            })
            .collect();
        let mut ordered: Vec<WindowId> = Vec::new();
        for id in self.focus_stack.order_snapshot() {
            if visible.contains(&id) {
                ordered.push(id);
            }
        }
        // 焦点栈里没有的（理论上不会）补在后面
        for id in visible {
            if !ordered.contains(&id) {
                ordered.push(id);
            }
        }
        ordered
    }

    /// `Mod+Tab`：第一次打开切换器，之后每次推进选择
    pub fn open_or_advance_switcher(&mut self, forward: bool) {
        let windows = self.mru_windows();
        if windows.is_empty() {
            return;
        }

        match self.switcher.as_mut() {
            Some(switcher) => {
                let len = switcher.windows.len();
                switcher.selected = if forward {
                    (switcher.selected + 1) % len
                } else {
                    (switcher.selected + len - 1) % len
                };
            }
            None => {
                let len = windows.len();
                let selected = if len <= 1 {
                    0
                } else if forward {
                    1
                } else {
                    len - 1
                };
                self.switcher = Some(crate::state::SwitcherState { windows, selected });
                tracing::debug!(len, selected, "打开窗口切换器");
            }
        }

        self.publish_switcher();
    }

    /// 修饰键松开 / 回车：把选择落实成焦点
    pub fn commit_switcher(&mut self) {
        let Some(switcher) = self.switcher.take() else {
            return;
        };
        if let Some(id) = switcher.windows.get(switcher.selected).copied() {
            tracing::debug!(id, "切换器提交");
            self.focus_window(self.window_of(id));
        }
        self.publish_switcher();
    }

    /// Esc：取消
    pub fn cancel_switcher(&mut self) {
        if self.switcher.take().is_some() {
            self.publish_switcher();
        }
    }

    /// 清理已经结束的动画（需要的话把几何真正应用给客户端）；返回是否还有动画在跑
    pub fn tick_animations(&mut self, now: std::time::Instant) -> bool {
        let finished: Vec<(WindowId, bool)> = self
            .window_anims
            .iter()
            .filter(|(_, anim)| anim.finished(now))
            .map(|(id, anim)| (*id, anim.commit_geometry))
            .collect();

        for (id, commit) in finished {
            self.window_anims.remove(&id);
            if commit {
                // 动画结束才真正 configure 到目标尺寸 + 移到目标位置
                self.apply_geometry(id);
            }
        }

        let mut active = !self.window_anims.is_empty();
        // Overview 里有窗口缩略图时也要持续重绘（拖动/切换时）
        if self.overview_open {
            active = true;
        }
        active
    }

    /// 某个窗口当前的变换
    ///
    /// 优先级：正在跑的矩形动画 > Overview 缩略图 > 原样
    pub fn window_transform(
        &self,
        window: &Window,
        now: std::time::Instant,
    ) -> crate::scene::WindowTransform {
        let Some(id) = self.id_of(window) else {
            return crate::scene::WindowTransform::IDENTITY;
        };

        // 正在拖动缩略图：跟手
        if let Some(drag) = self.overview_drag {
            if drag.id == id {
                let thumb = self
                    .overview_rect_for(id)
                    .map(|rect| (rect.w, rect.h))
                    .unwrap_or((output_w_or(self), 160));
                let loc = MjPoint::new(
                    drag.current.x.round() as i32 - drag.grab_offset.x,
                    drag.current.y.round() as i32 - drag.grab_offset.y,
                );
                return crate::scene::WindowTransform::to_rect(MjRect::new(
                    loc.x, loc.y, thumb.0, thumb.1,
                ));
            }
        }

        if let Some(anim) = self.window_anims.get(&id) {
            return crate::scene::WindowTransform::to_rect(anim.rect_at(now));
        }

        if self.overview_open {
            if let Some(rect) = self.overview_rect_for(id) {
                return crate::scene::WindowTransform::to_rect(rect);
            }
        }

        crate::scene::WindowTransform::IDENTITY
    }

    /// Overview 里第 `slot` 个工作区框的矩形
    fn overview_box(&self, slot: usize) -> MjRect {
        let output = self.output_rect();
        let count = self.workspaces.count().clamp(1, 4);
        let margin = 60;
        let gap = 24;
        let box_h = 220;
        let box_w = ((output.w - margin * 2 - gap * (count as i32 - 1)) / count as i32).max(80);
        let box_x = margin + slot as i32 * (box_w + gap);
        let box_y = output.y + 70;
        MjRect::new(box_x, box_y, box_w, box_h)
    }

    /// 工作区的显示顺序（当前工作区在最左边）
    fn overview_order(&self) -> Vec<usize> {
        let active = self.workspaces.active();
        let count = self.workspaces.count().clamp(1, 4);
        let mut order = vec![active];
        for index in 0..self.workspaces.count() {
            if index != active && order.len() < count {
                order.push(index);
            }
        }
        order
    }

    /// 指针在哪个工作区框里
    pub fn overview_workspace_at(&self, pos: MjPoint) -> Option<usize> {
        self.overview_order()
            .iter()
            .enumerate()
            .find(|(slot, _)| self.overview_box(*slot).contains(pos))
            .map(|(_, workspace)| *workspace)
    }

    /// 指针下命中的缩略图（返回窗口 id 与"指针-缩略图左上角"的偏移）
    pub fn overview_hit(&self, pos: MjPoint) -> Option<(WindowId, MjPoint)> {
        for entry in &self.windows {
            let Some(rect) = self.overview_rect_for(entry.id) else {
                continue;
            };
            if rect.contains(pos) {
                return Some((entry.id, MjPoint::new(pos.x - rect.x, pos.y - rect.y)));
            }
        }
        None
    }

    /// Overview 里每个窗口的缩略图矩形（按工作区分组、横排）
    fn overview_rect_for(&self, id: WindowId) -> Option<MjRect> {
        let entry = self.entry(id)?;
        let output = self.output_rect();

        let count = self.workspaces.count().clamp(1, 4);
        let margin = 60;
        let gap = 24;
        let box_h = 220;
        let box_w = ((output.w - margin * 2 - gap * (count as i32 - 1)) / count as i32).max(80);

        // 当前工作区在最左边，其余按顺序
        let workspace = entry.managed.workspace;
        let visible_order: Vec<usize> = {
            let active = self.workspaces.active();
            let mut order = vec![active];
            for index in 0..self.workspaces.count() {
                if index != active && order.len() < count {
                    order.push(index);
                }
            }
            order
        };
        let slot = visible_order.iter().position(|w| *w == workspace)?;

        let area = self.overview_box(slot);
        let box_x = area.x;
        let box_y = area.y;

        // 同一工作区里的窗口：按 id 顺序轻微错开，像叠放的缩略图
        let index_in_workspace = self
            .windows
            .iter()
            .filter(|entry| entry.managed.workspace == workspace)
            .position(|entry| entry.id == id)
            .unwrap_or(0) as i32;

        // 缩放到 box 里：以最大窗口尺寸为基准算一个统一比例
        let scale = 0.16_f64;
        let thumb_w = (output.w as f64 * scale) as i32;
        let thumb_h = (output.h as f64 * scale) as i32;
        let offset = 12 + index_in_workspace * 8;

        Some(MjRect::new(
            box_x + offset,
            box_y + offset,
            thumb_w.min(box_w - 16),
            thumb_h.min(box_h - 16),
        ))
    }

    /// Overview 里按下缩略图：开始拖拽
    pub fn begin_overview_drag(&mut self, pos: MjPoint) -> bool {
        let Some((id, offset)) = self.overview_hit(pos) else {
            return false;
        };
        let from_workspace = self
            .entry(id)
            .map(|entry| entry.managed.workspace)
            .unwrap_or(0);
        self.overview_drag = Some(crate::state::OverviewDrag {
            id,
            grab_offset: convert::point_from_mj(offset),
            current: smithay::utils::Point::<f64, smithay::utils::Logical>::from((pos.x as f64, pos.y as f64)),
            start: smithay::utils::Point::<f64, smithay::utils::Logical>::from((pos.x as f64, pos.y as f64)),
            from_workspace,
        });
        // 拖拽期间不要有其它动画抢这个窗口
        self.window_anims.remove(&id);
        tracing::debug!(id, from_workspace, "开始拖动窗口缩略图");
        self.mark_dirty();
        true
    }

    /// Overview 里拖动中
    pub fn update_overview_drag(&mut self, pos: MjPoint) {
        if let Some(drag) = self.overview_drag.as_mut() {
            drag.current = smithay::utils::Point::<f64, smithay::utils::Logical>::from((pos.x as f64, pos.y as f64));
            self.mark_dirty();
        }
    }

    /// Overview 里松手：把窗口丢到落点所在的工作区
    pub fn finish_overview_drag(&mut self, pos: MjPoint) {
        let Some(drag) = self.overview_drag.take() else {
            return;
        };
        let target = self.overview_workspace_at(pos);

        // 没怎么动 = 这是"点一下缩略图"，不是拖拽：切到那个窗口并收起 Overview
        let moved = (pos.x as f64 - drag.start.x).abs() > 4.0
            || (pos.y as f64 - drag.start.y).abs() > 4.0;
        if !moved {
            tracing::debug!(id = drag.id, "点选缩略图：激活窗口");
            if let Some(window) = self.window_of(drag.id) {
                if self.overview_open {
                    self.toggle_overview();
                }
                self.focus_window(Some(window));
            }
            return;
        }

        match target {
            Some(workspace) if workspace != drag.from_workspace => {
                let workspace = self.workspaces.ensure(workspace);
                if let Some(entry) = self.entry_mut(drag.id) {
                    entry.managed.workspace = workspace;
                }
                tracing::debug!(id = drag.id, workspace, "把窗口拖到别的工作区");
                self.normalize_workspaces();
                self.apply_overview_visibility();
                self.publish_state();
            }
            _ => {}
        }

        // 飞回目标工作区的缩略图位置
        let from = self
            .overview_rect_for(drag.id)
            .map(|rect| {
                MjRect::new(
                    drag.current.x.round() as i32 - drag.grab_offset.x,
                    drag.current.y.round() as i32 - drag.grab_offset.y,
                    rect.w,
                    rect.h,
                )
            })
            .unwrap_or(MjRect::new(0, 0, 160, 100));
        if let Some(to) = self.overview_rect_for(drag.id) {
            self.window_anims.insert(
                drag.id,
                crate::state::RectAnim {
                    start: std::time::Instant::now(),
                    duration: std::time::Duration::from_millis(160),
                    from,
                    to,
                    commit_geometry: false,
                },
            );
        }
        self.mark_dirty();
    }

    /// Overview 打开时把所有工作区的窗口都放到 Space 里（否则看不到别的 workspace）
    pub fn apply_overview_visibility(&mut self) {
        let mut to_map = Vec::new();
        for entry in &self.windows {
            if self.space.element_location(&entry.window).is_none() {
                to_map.push((
                    entry.window.clone(),
                    convert::point_from_mj(entry.managed.rect.loc()),
                ));
            }
        }
        for (window, loc) in to_map {
            self.space.map_element(window, loc, false);
        }
        self.mark_dirty();
    }

    /// 打开/关闭 Overview 时让所有窗口"飞"到缩略图位置 / 飞回来
    fn animate_overview(&mut self, open: bool) {
        let now = std::time::Instant::now();
        let ids: Vec<WindowId> = self.windows.iter().map(|entry| entry.id).collect();

        for id in ids {
            let Some(real) = self.entry(id).map(|entry| entry.managed.rect) else {
                continue;
            };
            let thumb = self.overview_rect_for(id).unwrap_or(real);
            // 打开：真实几何 → 缩略图；关闭：缩略图 → 真实几何
            let (from, to) = if open { (real, thumb) } else { (thumb, real) };

            self.window_anims.insert(
                id,
                crate::state::RectAnim {
                    start: now,
                    duration: std::time::Duration::from_millis(220),
                    from,
                    to,
                    commit_geometry: false,
                },
            );
        }
    }

    /// 开关 Overview（应用网格/搜索）。打开时把键盘焦点交给 overlay surface。
    pub fn toggle_overview(&mut self) {
        self.overview_open = !self.overview_open;
        tracing::debug!(open = self.overview_open, "切换 Overview");

        if self.overview_open {
            // 先把别的 workspace 的窗口也放进 Space，才能看到全部缩略图
            self.apply_overview_visibility();
            self.animate_overview(true);
        } else {
            self.set_component_activated(crate::components::ShellRole::Overview, false);
            self.overview_drag = None;
            self.animate_overview(false);
            // 非当前工作区的窗口立即收回
            self.apply_workspace_visibility();
        }

        if self.overview_open {
            // 立刻尝试聚焦（如果 overlay 已经映射好了）；否则等它 commit 时再聚焦
            self.focus_overview_surface();
        } else {
            // 关掉后把焦点还给 MRU 窗口
            let active = self.workspaces.active();
            let visible = self.visible_on(active);
            let target = self
                .focus_stack
                .most_recent_where(|id| visible.contains(&id))
                .and_then(|id| self.window_of(id));
            self.focus_window(target);
        }

        if let Some(control) = self.control.as_ref() {
            control.publish_overview(self.overview_open);
        }
    }

    /// 找到 mojia-overview 这个 layer surface 并聚焦
    pub fn focus_overview_surface(&mut self) -> bool {
        use smithay::desktop::{layer_map_for_output, WindowSurfaceType};

        let Some(output) = self.space.outputs().next().cloned() else {
            return false;
        };

        let mut surface = None;
        {
            let map = layer_map_for_output(&output);
            for layer in map.layers() {
                if layer.namespace() == "mojia-overview" && layer.can_receive_keyboard_focus() {
                    surface = Some(layer.wl_surface().clone());
                    break;
                }
            }
        }

        match surface {
            Some(surface) => {
                self.focus_layer_surface(surface);
                let _ = WindowSurfaceType::TOPLEVEL;
                true
            }
            None => false,
        }
    }

    /// 把切换器状态推给 Shell（空列表 = 收起）
    pub fn publish_switcher(&mut self) {
        let Some(control) = self.control.as_ref() else {
            return;
        };

        match self.switcher.as_ref() {
            Some(switcher) => {
                let windows = switcher
                    .windows
                    .iter()
                    .filter_map(|id| {
                        let entry = self.entry(*id)?;
                        Some(ipc::WindowInfo {
                            id: entry.id,
                            app_id: entry.app_id.clone(),
                            title: entry.title.clone(),
                            workspace: entry.managed.workspace,
                            focused: Some(entry.id) == self.focused_id(),
                            snapped: match entry.managed.kind {
                                WindowKind::Floating => None,
                                WindowKind::Snapped(zone) => Some(snap_zone_name(zone).to_string()),
                                WindowKind::Fullscreen => Some("fullscreen".to_string()),
                            },
                            x: frame_rect(entry).x,
                            y: frame_rect(entry).y,
                            width: frame_rect(entry).w,
                            height: frame_rect(entry).h,
                            foreign_identifier: entry.foreign_identifier.clone(),
                        })
                    })
                    .collect();
                control.publish_switcher(windows, Some(switcher.selected));
            }
            None => control.publish_switcher(Vec::new(), None),
        }
    }
}


fn output_w_or(state: &Mojia) -> i32 {
    state.output_rect().w
}

/// 两个矩形是否相交（完全包含也算）
fn intersects(a: MjRect, b: MjRect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// 指针命中的 X11 装饰部位
#[derive(Debug, Clone)]
pub enum DecorationHit {
    /// 关闭 / 最大化按钮
    Button(Window, crate::decorations::HeaderHit),
    /// 边框缩放
    Resize(Window, crate::grabs::resize_grab::ResizeEdge),
    /// 标题栏空白：拖动窗口
    Drag(Window),
}

/// 窗口外框（含合成器画的标题栏）：截图预览用
fn frame_rect(entry: &WindowEntry) -> MjRect {
    let rect = entry.managed.rect;
    let header = if entry.window.x11_surface().is_some()
        && !matches!(entry.managed.kind, mojia_wm::WindowKind::Fullscreen)
    {
        crate::decorations::HEADER_HEIGHT
    } else {
        0
    };
    MjRect::new(rect.x, rect.y - header, rect.w, rect.h + header)
}

/// `auto`（或空）= 不改分辨率；`1920x1080` / `1920x1080@60` → smithay `Mode`
///
/// 刷新率单位是 Hz（gsettings 里人写的是 `@60`），协议里是 mHz，转换在这里做一次。
fn parse_mode_spec(spec: &str) -> Result<Option<smithay::output::Mode>, String> {
    let spec = spec.trim();
    if spec.is_empty() || spec == "auto" {
        return Ok(None);
    }
    let (size, refresh) = match spec.split_once('@') {
        Some((size, refresh)) => (size, Some(refresh)),
        None => (spec, None),
    };
    let (width, height) = size
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("要写成 `1920x1080` 或 `1920x1080@60`，收到 {spec}"))?;
    let width: i32 = width.trim().parse().map_err(|_| format!("宽度不是数字：{width}"))?;
    let height: i32 = height.trim().parse().map_err(|_| format!("高度不是数字：{height}"))?;
    let refresh = match refresh {
        Some(value) => {
            let hz: f64 = value.trim().parse().map_err(|_| format!("刷新率不是数字：{value}"))?;
            (hz * 1000.0).round() as i32
        }
        // 0 = "这一尺寸随便哪个刷新率"（由后端按模式列表匹配）
        None => 0,
    };
    if width <= 0 || height <= 0 {
        return Err(format!("尺寸不合法：{width}x{height}"));
    }
    Ok(Some(smithay::output::Mode {
        size: (width, height).into(),
        refresh,
    }))
}

/// `normal` / `90` / `180` / `270` → 用户方向
///
/// 只认这四个：`flipped*` 是 wlr-randr 那种工具才用的镜像态，设置界面不暴露。
/// 认不出来就 `Normal`（**不要**猜成 90 让人把屏幕转坏）。
fn parse_user_transform(spec: &str) -> smithay::utils::Transform {
    use smithay::utils::Transform;
    match spec.trim() {
        "90" => Transform::_90,
        "180" => Transform::_180,
        "270" => Transform::_270,
        _ => Transform::Normal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_spec_auto_means_no_change() {
        assert!(parse_mode_spec("auto").unwrap().is_none());
        assert!(parse_mode_spec("").unwrap().is_none());
        assert!(parse_mode_spec("  auto  ").unwrap().is_none());
    }

    #[test]
    fn mode_spec_parses_size_and_refresh() {
        let mode = parse_mode_spec("1920x1080@60").unwrap().unwrap();
        assert_eq!((mode.size.w, mode.size.h), (1920, 1080));
        assert_eq!(mode.refresh, 60_000);

        // 小数刷新率（59.94 Hz 是真实存在的）
        let mode = parse_mode_spec("3840x2160@59.94").unwrap().unwrap();
        assert_eq!(mode.refresh, 59_940);

        // 不写刷新率 = 0，交给后端按尺寸匹配
        let mode = parse_mode_spec("1280x720").unwrap().unwrap();
        assert_eq!(mode.refresh, 0);
    }

    #[test]
    fn mode_spec_rejects_garbage() {
        assert!(parse_mode_spec("1920").is_err());
        assert!(parse_mode_spec("abcxdef").is_err());
        assert!(parse_mode_spec("0x0").is_err());
        assert!(parse_mode_spec("1920x1080@fast").is_err());
    }

    #[test]
    fn transform_spec_only_four_rotations() {
        use smithay::utils::Transform;
        assert_eq!(parse_user_transform("90"), Transform::_90);
        assert_eq!(parse_user_transform("180"), Transform::_180);
        assert_eq!(parse_user_transform("270"), Transform::_270);
        // 未知值退回 Normal，不猜
        assert_eq!(parse_user_transform("flipped90"), Transform::Normal);
        assert_eq!(parse_user_transform(""), Transform::Normal);
    }
}

/// 空闲判定：该不该熄屏（纯函数，单测用）。
///
/// 参数就四个事实：已经空闲多久、设定多少秒、有没有被抑制、现在是不是已经黑了。
/// 把它从 `maybe_blank` 里拆出来，是因为"多等一秒就熄屏"这种边界**必须**能测，
/// 而不是靠人盯着屏幕等一分钟。
fn should_blank(idle: std::time::Duration, delay_secs: Option<u32>, inhibited: bool, already_off: bool) -> bool {
    let Some(delay) = delay_secs else { return false };
    if delay == 0 || inhibited || already_off {
        return false;
    }
    idle >= std::time::Duration::from_secs(u64::from(delay))
}

/// 两块矩形的交集面积（0 = 不相交）
fn intersection_area(a: &MjRect, b: &MjRect) -> i64 {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.w).min(b.x + b.w);
    let y1 = (a.y + a.h).min(b.y + b.h);
    let w = (x1 - x0).max(0) as i64;
    let h = (y1 - y0).max(0) as i64;
    w * h
}

/// 挑一个窗口该落进哪块工作区（纯函数，便于单测）。
///
/// 优先级：**交集面积最大** → 指针所在那块 → 第一块（主输出）。
/// 第二条是必需的：窗口拖到两块屏中间时交集是 0，此时"跟着指针走"才符合直觉。
fn pick_output_area(areas: &[MjRect], rect: MjRect, pointer: Option<(i32, i32)>) -> Option<MjRect> {
    let best = areas
        .iter()
        .map(|area| (intersection_area(area, &rect), area))
        .filter(|(overlap, _)| *overlap > 0)
        .max_by_key(|(overlap, _)| *overlap);
    if let Some((_, area)) = best {
        return Some(*area);
    }
    if let Some((px, py)) = pointer {
        if let Some(area) = areas
            .iter()
            .find(|area| px >= area.x && px < area.x + area.w && py >= area.y && py < area.y + area.h)
        {
            return Some(*area);
        }
        // 指针也不在任何一块里（刚插拔完）：选离它最近的那块的边界内
        let nearest = areas.iter().min_by_key(|area| {
            let dx = (px - (area.x + area.w / 2)).abs() as i64;
            let dy = (py - (area.y + area.h / 2)).abs() as i64;
            dx * dx + dy * dy
        });
        if let Some(area) = nearest {
            return Some(*area);
        }
    }
    areas.first().copied()
}

#[cfg(test)]
mod multi_output_tests {
    use super::{intersection_area, pick_output_area, should_blank};
    use mojia_geom::Rect as MjRect;

    /// 两块 1280×800 并排（扩展桌面），主输出扣掉面板 32px
    fn side_by_side() -> Vec<MjRect> {
        vec![MjRect::new(0, 32, 1280, 728), MjRect::new(1280, 0, 1280, 760)]
    }

    #[test]
    fn blank_only_after_delay() {
        use std::time::Duration;
        // 没设置 / 设为 0 = 从不
        assert!(!should_blank(Duration::from_secs(9999), None, false, false));
        assert!(!should_blank(Duration::from_secs(9999), Some(0), false, false));
        // 差一秒不熄，正好到点才熄
        assert!(!should_blank(Duration::from_secs(59), Some(60), false, false));
        assert!(should_blank(Duration::from_secs(60), Some(60), false, false));
        assert!(should_blank(Duration::from_secs(61), Some(60), false, false));
    }

    #[test]
    fn blank_respects_inhibit_and_already_off() {
        use std::time::Duration;
        // 看视频/演示时不熄屏
        assert!(!should_blank(Duration::from_secs(9999), Some(60), true, false));
        // 已经黑了就别重复设（`set_screen_off` 本身幂等，但别每秒打日志）
        assert!(!should_blank(Duration::from_secs(9999), Some(60), false, true));
    }

    #[test]
    fn intersection_area_is_zero_when_apart() {
        let a = MjRect::new(0, 0, 100, 100);
        let b = MjRect::new(200, 0, 100, 100);
        assert_eq!(intersection_area(&a, &b), 0);
    }

    #[test]
    fn intersection_area_counts_overlap() {
        let a = MjRect::new(0, 0, 100, 100);
        let b = MjRect::new(50, 50, 100, 100);
        assert_eq!(intersection_area(&a, &b), 50 * 50);
    }

    #[test]
    fn window_on_first_output_stays_there() {
        let areas = side_by_side();
        let window = MjRect::new(100, 100, 400, 300);
        assert_eq!(pick_output_area(&areas, window, None), Some(areas[0]));
    }

    #[test]
    fn window_on_second_output_picks_second() {
        let areas = side_by_side();
        let window = MjRect::new(1400, 100, 400, 300);
        assert_eq!(pick_output_area(&areas, window, None), Some(areas[1]));
    }

    #[test]
    fn straddling_window_picks_bigger_overlap() {
        let areas = side_by_side();
        // 大部分在二号屏上（跨度 1200..2000，交叠 80 像素在 1 号屏）
        let window = MjRect::new(1200, 100, 800, 400);
        assert_eq!(pick_output_area(&areas, window, None), Some(areas[1]));
    }

    #[test]
    fn no_overlap_falls_back_to_pointer() {
        let areas = side_by_side();
        // 完全在两块之间（y 超出）——交集 0
        let window = MjRect::new(100, 2000, 400, 300);
        assert_eq!(pick_output_area(&areas, window, Some((1400, 400))), Some(areas[1]));
        assert_eq!(pick_output_area(&areas, window, Some((100, 400))), Some(areas[0]));
        // 指针也没有：退回主输出
        assert_eq!(pick_output_area(&areas, window, None), Some(areas[0]));
    }

    #[test]
    fn empty_output_list_yields_none() {
        assert_eq!(pick_output_area(&[], MjRect::new(0, 0, 10, 10), None), None);
    }
}
