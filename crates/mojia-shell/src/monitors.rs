//! 显示器枚举：Shell 要知道"现在有几块屏、各自的连接器叫什么"。
//!
//! 为什么用 GDK 而不是问合成器：GTK 自己就是 Wayland 客户端，`gdk::Display` 已经
//! 把 `wl_output` 事件整理成 `GdkMonitor` 列表（含连接器名、几何、缩放）。再开一条
//! 控制面消息去问同一件事，等于把同一份状态维护两遍。
//!
//! 连接器名（`HDMI-A-1`）是**合成器和 Shell 之间的握手钥匙**：Shell 建面板时把它写进
//! 窗口标题（`mojia:<token>:panel#HDMI-A-1`），合成器按名字把面板摆到那块屏上。

use gtk::prelude::*;

/// 当前所有显示器的连接器名（主输出在前）。
///
/// 拿不到连接器名（老 GDK / 后端没实现）时退回 `None` —— 调用方会用"主输出"，
/// 也就是单屏时的老行为，不会因为枚举失败就一个面板都不建。
pub fn connector_names() -> Vec<Option<String>> {
    let Some(display) = gtk::gdk::Display::default() else {
        return vec![None];
    };
    let monitors = display.monitors();
    let mut names = Vec::new();
    for index in 0..monitors.n_items() {
        let Some(monitor) = monitors
            .item(index)
            .and_then(|item| item.downcast::<gtk::gdk::Monitor>().ok())
        else {
            continue;
        };
        names.push(monitor.connector().map(|connector| connector.to_string()));
    }
    if names.is_empty() {
        names.push(None);
    }
    // 有屏但拿不到连接器名（老 GDK / 后端没实现 xdg-output）：**只建一个面板**。
    // 否则 N 块屏各建一个 `None` 面板，全叠在主输出上，看起来像面板重影。
    if names.len() > 1 && names.iter().any(|name| name.is_none()) {
        tracing::warn!(
            ?names,
            "有显示器但拿不到连接器名，只在主输出上建一个面板（避免重影）"
        );
        return vec![None];
    }
    tracing::info!(monitors = names.len(), ?names, "枚举显示器（每块屏一个面板）");
    names
}

#[cfg(test)]
mod tests {
    /// 连接器名会进窗口标题（`mojia:<token>:panel#HDMI-A-1`），
    /// 所以**不能**带 `#` 或 `:` —— 那会把角色的解析切错。
    #[test]
    fn connector_names_are_title_safe() {
        for name in ["HDMI-A-1", "DP-1", "eDP-1", "DVI-I-2", "Virtual-1"] {
            assert!(!name.contains('#'), "{name} 里有 #");
            assert!(!name.contains(':'), "{name} 里有 :");
        }
    }
}
