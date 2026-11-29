//! 窗口管理的胶水层：把 `mojia-wm` 的纯策略作用到 smithay 的 `Space` / xdg-shell 上。
//!
//! 分层约定：
//! - `mojia-wm` 决定"应该是什么几何/状态"（纯逻辑、可单测）
//! - 这里负责"怎么让客户端和 Space 变成那样"（configure、map/unmap、焦点）

use mojia_core::{Point as MjPoint, Rect as MjRect};
use mojia_wm::{detach_rect, detect_zone, Managed, SnapZone, WindowId, WindowKind};
use smithay::{desktop::Window, utils::IsAlive};
use tracing::debug;

use crate::{convert, ipc, state::Mojia};

/// 从 xdg_toplevel 读标题与 app_id（客户端在 commit 时设置）
pub fn window_title_and_app_id(window: &Window) -> (String, String) {
    use smithay::wayland::{compositor, shell::xdg::XdgToplevelSurfaceData};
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
        let size = mojia_core::Size::new(geometry.size.w.max(1), geometry.size.h.max(1));
        let rect = MjRect::new(loc.x, loc.y, size.w, size.h);

        debug!(id, workspace, %rect, "注册窗口");

        let (title, app_id) = window_title_and_app_id(&window);
        self.windows.push(WindowEntry {
            id,
            window: window.clone(),
            managed: Managed::new(id, workspace, rect),
            title,
            app_id,
        });
        self.space.map_element(window.clone(), loc, true);
        self.focus_stack.focus(id);

        // 打开动画：从 0.92 缩放到 1.0（用场景渲染的缩放路径）
        self.window_anims.insert(
            id,
            crate::state::WindowAnim {
                start: std::time::Instant::now(),
                duration: std::time::Duration::from_millis(160),
                from: 0.92,
                to: 1.0,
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
        if let Some(entry) = self.entry_mut(id) {
            entry.managed.set_client_size(size);
            if entry.title != title || entry.app_id != app_id {
                entry.title = title;
                entry.app_id = app_id;
                title_changed = true;
            }
        }
        if title_changed {
            self.publish_state();
        }
    }

    // ---------------------------------------------------------------- 几何

    fn configure_size(&mut self, window: &Window, rect: MjRect) {
        if let Some(toplevel) = window.toplevel() {
            let size = convert::size_from_mj(rect.size());
            toplevel.with_pending_state(|state| {
                state.size = Some(size);
            });
            toplevel.send_pending_configure();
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

        if kind != WindowKind::Floating {
            self.configure_size(&window, rect);
        }
        self.space
            .map_element(window, convert::point_from_mj(rect.loc()), false);
        self.mark_dirty();
    }

    // ---------------------------------------------------------------- 吸附

    pub fn snap_window(&mut self, id: WindowId, zone: SnapZone) {
        // 用工作区（扣掉面板/Dock 的独占区）而不是整个输出
        let output = self.work_area();
        if let Some(entry) = self.entry_mut(id) {
            entry.managed.apply_snap(zone, output);
        }
        self.apply_geometry(id);
        self.focus_window(self.window_of(id));
        self.publish_state();
    }

    pub fn snap_focused(&mut self, zone: SnapZone) {
        if let Some(id) = self.focused_id() {
            self.snap_window(id, zone);
        }
    }

    pub fn unsnap_window(&mut self, id: WindowId) {
        let Some(restored) = self.entry_mut(id).map(|entry| entry.managed.detach()) else {
            return;
        };
        if let Some(window) = self.window_of(id) {
            self.configure_size(&window, restored);
            self.space
                .map_element(window, convert::point_from_mj(restored.loc()), false);
        }
        self.mark_dirty();
        self.publish_state();
    }

    pub fn unsnap_focused(&mut self) {
        if let Some(id) = self.focused_id() {
            self.unsnap_window(id);
        }
    }

    /// Mod+Up / 双击标题栏：最大化 ⇄ 还原
    pub fn toggle_maximize_focused(&mut self) {
        let Some(id) = self.focused_id() else {
            return;
        };
        let kind = self.entry(id).map(|entry| entry.managed.kind);
        match kind {
            Some(WindowKind::Snapped(SnapZone::Maximized)) | Some(WindowKind::Fullscreen) => {
                self.unsnap_window(id)
            }
            _ => self.snap_window(id, SnapZone::Maximized),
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
        debug!(from, to = index, "切换工作区");
        self.apply_workspace_visibility();
        self.focus_top_of_active_workspace();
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
        self.workspaces.ensure(index);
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
            let on_active = entry.managed.workspace == active;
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

    /// 工作区 = 输出减去所有 layer surface 的独占区（面板、Dock）。
    pub fn work_area(&self) -> MjRect {
        use smithay::desktop::layer_map_for_output;

        let Some(output) = self.space.outputs().next().cloned() else {
            return MjRect::new(0, 0, 1280, 800);
        };
        let Some(geometry) = self.space.output_geometry(&output) else {
            return MjRect::new(0, 0, 1280, 800);
        };

        // 注意：non_exclusive_zone 是相对输出的坐标
        let zone = {
            let map = layer_map_for_output(&output);
            map.non_exclusive_zone()
        };

        MjRect::new(
            geometry.loc.x + zone.loc.x,
            geometry.loc.y + zone.loc.y,
            zone.size.w.max(1),
            zone.size.h.max(1),
        )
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

        let area = self.work_area();
        let affected: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|entry| !entry.managed.is_floating())
            .map(|entry| entry.id)
            .collect();

        for id in affected {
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
        if let Some(control) = &self.control {
            control.publish(&snapshot);
        }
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
            ipc::Request::Close { id } => {
                if let Some(window) = self.window_of(id) {
                    if let Some(toplevel) = window.toplevel() {
                        toplevel.send_close();
                    }
                }
            }
            ipc::Request::SwitchWorkspace { index } => self.switch_workspace(index),
            ipc::Request::CycleWindow { forward } => self.focus_mru(forward),
            ipc::Request::CloseOverview => {
                if self.overview_open {
                    self.toggle_overview();
                }
            }
            ipc::Request::Ping => {}
        }
    }
}

impl Mojia {
    // ---------------------------------------------------------------- 窗口切换器（Alt-Tab）

    /// 当前工作区、按 MRU 顺序排列的窗口
    fn mru_windows(&self) -> Vec<WindowId> {
        let active = self.workspaces.active();
        let visible = self.visible_on(active);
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

    /// 清理已经结束的动画；返回是否还有动画在跑
    pub fn tick_animations(&mut self, now: std::time::Instant) -> bool {
        self.window_anims
            .retain(|_, anim| !anim.finished(now));
        !self.window_anims.is_empty()
    }

    /// 某个窗口当前的变换（没有动画就是原样）
    pub fn window_transform(&self, window: &Window, now: std::time::Instant) -> crate::scene::WindowTransform {
        let Some(id) = self.id_of(window) else {
            return crate::scene::WindowTransform::IDENTITY;
        };
        match self.window_anims.get(&id) {
            Some(anim) => crate::scene::WindowTransform {
                scale: anim.scale_at(now),
            },
            None => crate::scene::WindowTransform::IDENTITY,
        }
    }

    /// 开关 Overview（应用网格/搜索）。打开时把键盘焦点交给 overlay surface。
    pub fn toggle_overview(&mut self) {
        self.overview_open = !self.overview_open;
        tracing::debug!(open = self.overview_open, "切换 Overview");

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
                        })
                    })
                    .collect();
                control.publish_switcher(windows, Some(switcher.selected));
            }
            None => control.publish_switcher(Vec::new(), None),
        }
    }
}
