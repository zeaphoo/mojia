//! Shell 组件（面板 / Dock / Overview / 切换器 / 通知 / 锁屏）。
//!
//! ## 为什么不用 layer-shell 的 C 库
//!
//! `zwlr_layer_shell_v1` 的**服务端**我们有（smithay 自带），但**客户端**要把
//! GtkWindow 变成 layer surface 就绕不开 GDK 内部：GTK 只会给 wl_surface 分配
//! `xdg_toplevel` 角色，上游 `gtk4-layer-shell` 是靠**劫持 libwayland、假装自己
//! 是 xdg_wm_base 服务端**才把 GTK 骗过去的（见它的 `xdg-surface-server.c`）。
//! 那套做法没法在 Rust 里干净复刻，所以这里改成**自己实现同等功能**。
//!
//! ## 做法：带 token 的标题 = 组件声明
//!
//! Shell 的窗口仍是普通 `xdg_toplevel`（GTK 原生支持），标题形如：
//!
//! ```text
//! mojia:<token>:panel         顶部面板（独占 34px）
//! mojia:<token>:dock          底部 Dock（居中，按自身高度独占）
//! mojia:<token>:overview      全屏覆盖层（拿键盘焦点）
//! mojia:<token>:switcher      居中覆盖层
//! mojia:<token>:notifications 右上角覆盖层
//! mojia:<token>:osd         底部居中覆盖层（音量/亮度提示）
//! mojia:<token>:lock          锁屏（锁定时只渲染它）
//! ```
//!
//! 合成器识别后：按角色排版、预留工作区、控制层序与焦点，并且**不把它当窗口**
//! （不进窗口列表、不参与吸附与切换）。token 由合成器生成、只通过环境变量交给
//! 它自己拉起的 Shell，别的客户端冒充不了。

use mojia_geom::Rect;
use smithay::{
    desktop::Window,
    utils::{Logical, Size},
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
};
use tracing::debug;

use crate::state::Mojia;

/// 组件角色
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellRole {
    Panel,
    Dock,
    Overview,
    Switcher,
    Notifications,
    /// 底部居中的 OSD（音量/亮度提示），不占工作区、不拿焦点
    Osd,
    /// 截图选区覆盖层：全屏、拿键盘（Esc/回车）、不改工作区
    Screenshot,
    Lock,
}

impl ShellRole {
    pub fn parse(value: &str) -> Option<ShellRole> {
        match value {
            "panel" => Some(ShellRole::Panel),
            "dock" => Some(ShellRole::Dock),
            "overview" => Some(ShellRole::Overview),
            "switcher" => Some(ShellRole::Switcher),
            "notifications" => Some(ShellRole::Notifications),
            "osd" => Some(ShellRole::Osd),
            "screenshot" => Some(ShellRole::Screenshot),
            "lock" => Some(ShellRole::Lock),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ShellRole::Panel => "panel",
            ShellRole::Dock => "dock",
            ShellRole::Overview => "overview",
            ShellRole::Switcher => "switcher",
            ShellRole::Notifications => "notifications",
            ShellRole::Osd => "osd",
            ShellRole::Screenshot => "screenshot",
            ShellRole::Lock => "lock",
        }
    }

    /// 尺寸由合成器决定（面板/全屏层）
    pub fn fixed_size(self) -> bool {
        matches!(
            self,
            ShellRole::Panel | ShellRole::Overview | ShellRole::Lock | ShellRole::Screenshot
        )
    }

    /// 需要键盘焦点（概览的搜索框、锁屏的密码框）
    pub fn wants_keyboard(self) -> bool {
        matches!(self, ShellRole::Overview | ShellRole::Lock | ShellRole::Screenshot)
    }

    /// 需要 `xdg_toplevel` 的 activated 状态
    ///
    /// 面板/Dock 不抢键盘焦点，但它们的按钮要弹 **popover** —— GTK 只在窗口
    /// "已激活"时才真正创建 `xdg_popup`（否则 `popup()` 静默失败，
    /// 表现就是"点了没反应"）。这和键盘收不到按键是同一个根因的不同表现。
    pub fn wants_activated(self) -> bool {
        // OSD 只是提示，不需要 activated（也不需要抢焦点）
        !matches!(self, ShellRole::Lock | ShellRole::Osd)
    }
}

/// Dock 自动隐藏策略
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockAutohide {
    /// 一直显示
    Never,
    /// 只在"有窗口压到 Dock 区域"时隐藏（类似 Ubuntu Dock）
    Intelligent,
    /// 一直隐藏，指针碰到屏幕下边缘才出来
    Always,
}

impl DockAutohide {
    pub fn parse(value: &str) -> Option<DockAutohide> {
        match value {
            "never" => Some(DockAutohide::Never),
            "intelligent" => Some(DockAutohide::Intelligent),
            "always" => Some(DockAutohide::Always),
            _ => None,
        }
    }
}

/// 指针离屏幕下边缘多少像素时唤起自动隐藏的 Dock
pub const DOCK_REVEAL_HEIGHT: i32 = 2;

/// 解析组件标题：`mojia:<token>:<role>` 或 `mojia:<token>:<role>#<连接器名>`。
///
/// 和 Shell 的 `surface::role_window_on` 是**一对**：那边拼、这边拆。
/// 单独拎成纯函数是为了能单测（`Mojia` 里没法便宜地构造 token）。
pub fn parse_component_title(
    expected_token: &str,
    title: &str,
) -> Option<(ShellRole, Option<String>)> {
    let rest = title.strip_prefix("mojia:")?;
    let (token, rest) = rest.split_once(':')?;
    if token != expected_token {
        return None;
    }
    let (role, output) = match rest.split_once('#') {
        Some((role, output)) if !output.is_empty() => (role, Some(output.to_string())),
        Some((role, _)) => (role, None),
        None => (rest, None),
    };
    Some((ShellRole::parse(role)?, output))
}

/// `mojia-drm-HDMI-A-1` → `HDMI-A-1`（组件标题里带的就是这个短名）
pub fn connector_name(output: &str) -> &str {
    output.strip_prefix("mojia-drm-").unwrap_or(output)
}

/// 两个连接器名说的是不是同一块屏。
///
/// 三个来源的写法不一样：内核/sysfs `HDMI-A-1`、我们的 `wl_output` 名
/// `mojia-drm-HDMI-A-1`、以及（早期 bug 留下的）`HDMIA`。归一化后比对，
/// 不做映射表 —— 映射表一定会和现实脱节。
pub fn same_connector(a: &str, b: &str) -> bool {
    mojia_settings_core::outputs::normalize_connector(a)
        == mojia_settings_core::outputs::normalize_connector(b)
}

/// 面板高度（和 Shell 的 CSS min-height 对齐）
pub const PANEL_HEIGHT: i32 = 34;
/// Dock 下方留白
pub const DOCK_MARGIN: i32 = 8;

/// 一个已提升为组件的窗口
#[derive(Debug, Clone)]
pub struct Component {
    pub role: ShellRole,
    pub window: Window,
    /// 这块组件挂在哪块屏上（`None` = 主输出）。
    ///
    /// 标题里带 `#<连接器名>`（`mojia:<token>:panel#HDMI-A-1`）：Shell 给每块屏
    /// 各建一个面板，合成器据此把它们摆到各自的屏上（docs/22 §78）。
    pub output: Option<String>,
    pub rect: Rect,
    /// 客户端已经提交过尺寸（居中/右上角布局依赖它）
    pub sized: bool,
    pub mapped: bool,
    /// 自动隐藏中（只有 Dock 会用到）：不渲染、不占工作区、不参与命中测试
    pub hidden: bool,
}

impl Mojia {
    pub fn generate_shell_token() -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0) as u64;
        format!("{:08x}{:04x}", nanos, std::process::id() & 0xffff)
    }

    /// 标题 → (角色, 屏)。第二项是连接器名（`HDMI-A-1`），`None` = 主输出。
    pub fn shell_component_of_title(&self, title: &str) -> Option<(ShellRole, Option<String>)> {
        parse_component_title(&self.shell_token, title)
    }

    /// 某块屏的几何（`None` / 认不出的名字 → 主输出）
    pub fn output_rect_named(&self, name: Option<&str>) -> Rect {
        let Some(name) = name else {
            return self.output_rect();
        };
        self.space
            .outputs()
            .find(|output| same_connector(&output.name(), name))
            .and_then(|output| self.space.output_geometry(output))
            .map(crate::convert::rect_to_mj)
            .unwrap_or_else(|| self.output_rect())
    }

    pub fn component_for(&self, window: &Window) -> Option<&Component> {
        self.components.iter().find(|c| &c.window == window)
    }

    pub fn component_mut(&mut self, window: &Window) -> Option<&mut Component> {
        self.components.iter_mut().find(|c| &c.window == window)
    }

    pub fn is_component(&self, window: &Window) -> bool {
        self.component_for(window).is_some()
    }

    /// 组件应该占的矩形（`None` = 等客户端先提交尺寸）
    pub fn component_rect(
        &self,
        role: ShellRole,
        output_name: Option<&str>,
        client: Size<i32, Logical>,
    ) -> Option<Rect> {
        let output = self.output_rect_named(output_name);
        Some(match role {
            ShellRole::Panel => Rect::new(output.x, output.y, output.w, PANEL_HEIGHT),
            ShellRole::Overview | ShellRole::Lock | ShellRole::Screenshot => output,
            ShellRole::Dock => {
                if client.w <= 0 || client.h <= 0 {
                    return None;
                }
                Rect::new(
                    output.x + (output.w - client.w) / 2,
                    output.y + output.h - client.h - DOCK_MARGIN,
                    client.w,
                    client.h,
                )
            }
            ShellRole::Switcher => {
                if client.w <= 0 || client.h <= 0 {
                    return None;
                }
                Rect::new(
                    output.x + (output.w - client.w) / 2,
                    output.y + (output.h - client.h) / 2,
                    client.w,
                    client.h,
                )
            }
            ShellRole::Notifications => {
                if client.w <= 0 || client.h <= 0 {
                    return None;
                }
                Rect::new(output.x + output.w - client.w - 12, output.y + 46, client.w, client.h)
            }
            // OSD：底部居中，离 Dock 上方一点；不参与 exclusive zone
            ShellRole::Osd => {
                if client.w <= 0 || client.h <= 0 {
                    return None;
                }
                let margin = self.component_reserved_on(output_name).1 + 16;
                Rect::new(
                    output.x + (output.w - client.w) / 2,
                    output.y + output.h - client.h - margin,
                    client.w,
                    client.h,
                )
            }
        })
    }

    /// 某块屏上被面板/Dock 占掉的高度。
    ///
    /// 每块屏可以有自己的面板（Shell 按显示器各建一个），所以这里必须按屏算 ——
    /// 以前是全局一个值，多输出时二号屏会被"一号屏的面板高度"顶掉一条。
    pub fn component_reserved_on(&self, output_name: Option<&str>) -> (i32, i32) {
        let mut top = 0;
        let mut bottom = 0;
        for component in &self.components {
            if !component.mapped {
                continue;
            }
            // 组件的屏和查询的屏要对上（都没有名字 = 都算主输出）
            let same = match (component.output.as_deref(), output_name) {
                (None, None) => true,
                (Some(a), Some(b)) => same_connector(a, b),
                _ => false,
            };
            if !same {
                continue;
            }
            match component.role {
                ShellRole::Panel => top = top.max(component.rect.h),
                ShellRole::Dock => bottom = bottom.max(component.rect.h + DOCK_MARGIN),
                _ => {}
            }
        }
        (top, bottom)
    }

    /// 把刚注册的窗口提升成组件（如果它的标题声明了角色）
    pub fn maybe_promote(&mut self, window: &Window) -> bool {
        let (title, app_id) = crate::wm::window_title_and_app_id(window);
        tracing::trace!(%title, %app_id, "检查组件标题");
        let Some((role, output)) = self.shell_component_of_title(&title) else {
            return false;
        };
        if self.is_component(window) {
            return false;
        }

        // 从窗口管理里摘出来
        if let Some(id) = self.id_of(window) {
            self.windows.retain(|entry| entry.id != id);
            self.focus_stack.remove(id);
            self.window_anims.remove(&id);
        }

        let client = window.geometry().size;
        let sized = client.w > 0 && client.h > 0;
        let rect = self
            .component_rect(role, output.as_deref(), client)
            .unwrap_or_else(|| Rect::new(0, 0, 1, 1));

        // info 而不是 debug：这是**启动自检**的关键信号（脚本 grep 它判断
        // "面板/Dock 到底有没有被认成组件"）。组件就那几个，不会刷屏。
        tracing::info!(
            role = role.name(),
            output = output.as_deref().unwrap_or("-"),
            %rect,
            sized,
            "提升为 Shell 组件"
        );

        // 组件从窗口列表里摘掉了：立刻重发一次快照，否则 Shell 会一直显示一个
        // "空 app_id 的幽灵窗口"（Dock 里多一个通用图标）直到下次 publish。
        self.publish_state();

        self.components.push(Component {
            role,
            output,
            window: window.clone(),
            rect,
            sized,
            mapped: false,
            hidden: false,
        });

        // 固定尺寸的角色：立刻下发 configure（宽度=输出宽，高度=角色高度）
        if role.fixed_size() {
            self.configure_component_size(window, rect);
        }
        self.place_component(window, rect);
        self.mark_dirty();
        true
    }

    /// 组件的几何可能变了（客户端提交了新尺寸）→ 重新排版
    pub fn layout_components(&mut self) {
        let windows: Vec<Window> = self.components.iter().map(|c| c.window.clone()).collect();
        for window in windows {
            let client = window.geometry().size;
            let Some((role, output, old_rect, sized)) = self
                .component_for(&window)
                .map(|c| (c.role, c.output.clone(), c.rect, c.sized))
            else {
                continue;
            };
            let Some(rect) = self.component_rect(role, output.as_deref(), client) else {
                continue;
            };
            let now_sized = client.w > 0 && client.h > 0;
            // 客户端第一次按我们下发的尺寸提交：configure 真的往返成功了。
            // 启动自检靠这一条区分"我们发过 configure"和"客户端收到了"。
            if now_sized && !sized {
                tracing::info!(
                    role = role.name(),
                    client_w = client.w,
                    client_h = client.h,
                    %rect,
                    "组件已按尺寸提交（configure 往返成功）"
                );
            }
            if rect == old_rect && sized {
                continue;
            }
            if let Some(component) = self.component_mut(&window) {
                component.rect = rect;
                component.sized = now_sized;
            }
            self.place_component(&window, rect);
        }
        self.mark_dirty();
        // Dock 尺寸变了（比如固定项增减）→ 重新判定要不要让位
        self.update_dock_autohide();
    }

    fn place_component(&mut self, window: &Window, rect: Rect) {
        // 自动隐藏的组件：位置挪到屏幕外，这样命中测试不会命中它
        let hidden = self
            .component_for(window)
            .map(|c| c.hidden)
            .unwrap_or(false);
        let location = if hidden {
            let output_name = self.component_for(window).and_then(|c| c.output.clone());
            let output = self.output_rect_named(output_name.as_deref());
            smithay::utils::Point::<i32, smithay::utils::Logical>::from((
                rect.x,
                output.y + output.h + rect.h + 32,
            ))
        } else {
            crate::convert::point_from_mj(rect.loc())
        };
        self.space.map_element(window.clone(), location, false);
        let first_map = self
            .component_for(window)
            .map(|c| !c.mapped)
            .unwrap_or(false);
        if let Some(component) = self.component_mut(window) {
            component.mapped = true;
        }
        if first_map {
            // 启动自检要看"桌面上到底有没有东西"：这是那一刻的硬证据
            let (role, rect, output) = self
                .component_for(window)
                .map(|c| (c.role.name(), c.rect, c.output.clone()))
                .unwrap_or(("?", rect, None));
            tracing::info!(
                role,
                %rect,
                output = output.as_deref().unwrap_or("-"),
                "组件已上屏（mapped）"
            );
        }
        if let Some(role) = self.component_for(window).map(|c| c.role) {
            if role.wants_activated() {
                self.set_component_activated(role, true);
            }
            if role.wants_keyboard() {
                if let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) {
                    self.focus_layer_surface(surface);
                }
            }
        }
    }

    /// 面板/全屏组件要由我们决定尺寸（走 xdg_toplevel configure）
    fn configure_component_size(&mut self, window: &Window, rect: Rect) {
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(|state| {
                state.size = Some(crate::convert::size_from_mj(rect.size()));
            });
            toplevel.send_pending_configure();
        }
    }

    /// 给组件发 activated 状态。
    ///
    /// **这一步不能省**：光调 `keyboard.set_focus` 只让客户端收到 `wl_keyboard.enter`，
    /// GTK 却会因为 `xdg_toplevel` 没有 `activated` 而把窗口当成"未激活"，
    /// 于是既不给初始焦点、也**直接丢弃按键事件**（实测：能看到 focus 落在密码框上，
    /// 但按什么都没反应）。概览的搜索框、锁屏的密码框都踩过这个坑。
    pub fn set_component_activated(&mut self, role: ShellRole, activated: bool) {
        let windows: Vec<Window> = self
            .components
            .iter()
            .filter(|c| c.role == role)
            .map(|c| c.window.clone())
            .collect();
        for window in windows {
            if let Some(toplevel) = window.toplevel() {
                toplevel.with_pending_state(|state| {
                    if activated {
                        state.states.set(xdg_toplevel::State::Activated);
                    } else {
                        state.states.unset(xdg_toplevel::State::Activated);
                    }
                });
                toplevel.send_pending_configure();
            }
        }
    }

    /// 键盘型组件（概览/锁屏）每次提交都重新确认一遍焦点。
    ///
    /// 只在"提升"时设一次焦点不够：客户端内部重排（GTK 换焦点控件、重建表面）
    /// 之后，`xdg_toplevel` 的 activated 状态或键盘 enter 可能已经不被 GTK 认账，
    /// 表现就是"界面在、但敲键盘没反应"。这里多花一次 configure 换确定性。
    pub fn refocus_component_keyboard(&mut self, window: &Window) {
        let Some(role) = self.component_for(window).map(|c| c.role) else {
            return;
        };
        if role.wants_activated() {
            self.set_component_activated(role, true);
        }
        if role.wants_keyboard() {
            if let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) {
                self.focus_layer_surface(surface);
            }
        }
    }

    /// Dock 当前占的矩形（显示时的位置）
    pub fn dock_rect(&self) -> Option<Rect> {
        self.components
            .iter()
            .find(|c| c.role == ShellRole::Dock && c.mapped)
            .map(|c| c.rect)
    }

    /// Dock 是否处于自动隐藏状态
    pub fn dock_hidden(&self) -> bool {
        self.components
            .iter()
            .find(|c| c.role == ShellRole::Dock)
            .map(|c| c.hidden)
            .unwrap_or(false)
    }

    /// 显示/隐藏 Dock（自动隐藏策略下由指针与窗口决定）
    pub fn set_dock_hidden(&mut self, hidden: bool) {
        let Some(window) = self
            .components
            .iter()
            .find(|c| c.role == ShellRole::Dock)
            .map(|c| c.window.clone())
        else {
            return;
        };
        let changed = self
            .component_for(&window)
            .map(|c| c.hidden != hidden)
            .unwrap_or(false);
        if !changed {
            return;
        }
        if let Some(component) = self.component_mut(&window) {
            component.hidden = hidden;
        }
        let rect = self
            .component_for(&window)
            .map(|c| c.rect)
            .unwrap_or(Rect::new(0, 0, 1, 1));
        tracing::debug!(hidden, "Dock 自动隐藏状态切换");
        self.place_component(&window, rect);
        // 预留区变了：最大化/吸附的窗口要重新铺
        self.refresh_work_area();
        self.mark_dirty();
    }

    /// 给锁定状态用：返回锁屏组件（如果有）
    pub fn lock_component(&self) -> Option<&Component> {
        self.components
            .iter()
            .find(|c| c.role == ShellRole::Lock && c.mapped)
    }

    /// 清理已销毁的组件
    pub fn sync_components(&mut self) {
        use smithay::utils::IsAlive;
        self.components.retain(|c| {
            let alive = c.window.alive();
            if !alive {
                debug!(role = c.role.name(), "组件已销毁");
            }
            alive
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{connector_name, parse_component_title, ShellRole};

    #[test]
    fn component_title_without_output() {
        // 老的写法（单屏）：没有 `#`，落在主输出
        let parsed = parse_component_title("abc123", "mojia:abc123:panel").unwrap();
        assert_eq!(parsed.0, ShellRole::Panel);
        assert_eq!(parsed.1, None);
    }

    #[test]
    fn component_title_with_output() {
        let parsed = parse_component_title("abc123", "mojia:abc123:panel#HDMI-A-1").unwrap();
        assert_eq!(parsed.0, ShellRole::Panel);
        assert_eq!(parsed.1.as_deref(), Some("HDMI-A-1"));
    }

    #[test]
    fn component_title_with_empty_output_falls_back_to_primary() {
        // `#` 后面空着（客户端拼错了也不该把面板丢掉）
        let parsed = parse_component_title("abc123", "mojia:abc123:panel#").unwrap();
        assert_eq!(parsed.1, None);
    }

    #[test]
    fn component_title_rejects_wrong_token_or_role() {
        // token 不对 = 别的程序冒充面板
        assert!(parse_component_title("abc123", "mojia:zzz:panel").is_none());
        // 角色不认识
        assert!(parse_component_title("abc123", "mojia:abc123:not-a-role").is_none());
        // 不是我们的标题
        assert!(parse_component_title("abc123", "随便一个窗口标题").is_none());
    }

    #[test]
    fn same_connector_accepts_different_spellings() {
        use super::same_connector;
        // 三个来源对同一块屏的三种写法
        assert!(same_connector("mojia-drm-HDMI-A-1", "HDMI-A-1"));
        assert!(same_connector("HDMI-A-1", "hdmi-a-1"));
        // 早期 bug 留下的 `HDMIA`（没有序号）也能对上，但**只在没有歧义时**
        assert!(same_connector("mojia-drm-HDMIA", "HDMI-A"));
        // 不同屏绝不能相等
        assert!(!same_connector("HDMI-A-1", "HDMI-A-2"));
        assert!(!same_connector("DP-1", "HDMI-A-1"));
    }

    #[test]
    fn connector_name_strips_only_drm_prefix() {
        assert_eq!(connector_name("mojia-drm-HDMI-A-1"), "HDMI-A-1");
        // 嵌套后端的输出名本来就没有前缀
        assert_eq!(connector_name("mojia-0"), "mojia-0");
        assert_eq!(connector_name("mojia-drm-DP-2"), "DP-2");
    }
}
