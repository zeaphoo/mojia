//! Shell 组件窗口的创建。
//!
//! 我们不依赖 `gtk4-layer-shell`：Shell 的每个组件就是一个**普通 xdg_toplevel**，
//! 只是在标题里声明自己的角色（`mojia:<token>:panel` 之类）。合成器识别后按角色
//! 排版、预留工作区、控制层序与焦点——功能等价于 layer-shell，但完全用 GTK 原生
//! 能力实现（见 `mojia-comp/src/components.rs` 里的说明）。

use gtk::prelude::*;

/// 组件角色（字符串要和合成器那边对上）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Panel,
    Dock,
    Overview,
    Switcher,
    Notifications,
    /// 底部居中的 OSD（音量提示）
    Osd,
    /// 截图选区覆盖层（全屏、拿键盘）
    Screenshot,
    /// 锁屏（M4 下一步用它替换普通窗口角色）
    #[allow(dead_code)]
    Lock,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::Panel => "panel",
            Role::Dock => "dock",
            Role::Overview => "overview",
            Role::Switcher => "switcher",
            Role::Notifications => "notifications",
            Role::Osd => "osd",
            Role::Screenshot => "screenshot",
            Role::Lock => "lock",
        }
    }
}

/// 合成器通过环境变量交给我们的 token（防止别的程序冒充面板）
pub fn shell_token() -> String {
    std::env::var("MOJIA_SHELL_TOKEN").unwrap_or_default()
}

/// 建一个组件窗口。
///
/// 注意：**不要**设成 `.resizable(false)`——GTK 会忽略合成器下发的 configure，
/// 面板就拿不到"整屏宽"这个尺寸（这个坑 M2 踩过一次）。
pub fn role_window(app: &gtk::Application, role: Role, css_class: &str) -> gtk::Window {
    role_window_on(app, role, css_class, None)
}

/// 建一个**挂在指定屏上**的组件窗口。
///
/// `output` 是连接器名（`HDMI-A-1`）；合成器会把它摆到那块屏上，并按那块屏的
/// 几何算尺寸/位置。`None` = 主输出（老行为）。
///
/// 为什么用标题传：我们的组件本来就用标题声明角色（等价 layer-shell 的 namespace），
/// 加个 `#输出名` 后缀是最省的扩展方式 —— 不用新协议、不用共享内存。
pub fn role_window_on(
    app: &gtk::Application,
    role: Role,
    css_class: &str,
    output: Option<&str>,
) -> gtk::Window {
    let title = match output {
        Some(name) => format!("mojia:{}:{}#{}", shell_token(), role.name(), name),
        None => format!("mojia:{}:{}", shell_token(), role.name()),
    };
    let window = gtk::Window::builder()
        .application(app)
        .decorated(false)
        .title(title)
        .build();
    window.add_css_class(css_class);
    window
}

/// 运行期改角色（锁屏用：平时是普通窗口，锁定后变成 lock 组件）
#[allow(dead_code)]
pub fn set_role(window: &gtk::Window, role: Role) {
    window.set_title(Some(&format!("mojia:{}:{}", shell_token(), role.name())));
}
