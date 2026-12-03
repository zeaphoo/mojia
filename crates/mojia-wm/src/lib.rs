//! Mojia 的窗口管理策略层。
//!
//! 设计约束（见 docs/03-window-management.md）：
//! - **纯逻辑**：不依赖 Wayland、不做 IO、不知道 smithay 的存在。
//! - 输入不变则输出不变：便于单元测试和"录制-回放"调试。
//!
//! 目前实现的是 Stacking 语义（吸附 = 轻量 tiling）。M5 会在这里加
//! `trait LayoutEngine` 与 Tiling 引擎，届时 `Managed` 会成为引擎的输入。

pub mod focus;
pub mod night_light;
pub mod snap;
pub mod workspace;

pub use focus::FocusStack;
pub use snap::{detach_rect, detect_zone, SnapZone};
pub use workspace::Workspaces;

use mojia_geom::Rect;

/// 窗口在合成器内部的稳定标识（我们自己分配的递增 id）
pub type WindowId = u64;

/// 窗口的放置状态
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum WindowKind {
    /// 自由浮动
    Floating,
    /// 吸附到边缘区域（含"最大化"这一特殊区域）
    Snapped(SnapZone),
    /// 全屏（独占输出）
    Fullscreen,
}

/// 一个被管理的窗口的纯数据部分（几何、状态、归属工作区）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Managed {
    pub id: WindowId,
    pub workspace: usize,
    pub kind: WindowKind,
    /// 我们期望的几何。位置完全由我们决定；尺寸对浮动窗口是"客户端实际尺寸"，
    /// 对吸附/全屏窗口是我们 configure 给客户端的尺寸。
    pub rect: Rect,
    /// 吸附/最大化之前保存的几何，用于脱离时恢复
    pub restore: Option<Rect>,
    /// 是否最小化（吸附状态不丢：还原后回到原来的吸附几何）
    pub minimized: bool,
}

impl Managed {
    pub fn new(id: WindowId, workspace: usize, rect: Rect) -> Self {
        Managed {
            id,
            workspace,
            kind: WindowKind::Floating,
            rect,
            restore: None,
            minimized: false,
        }
    }

    pub fn is_floating(&self) -> bool {
        self.kind == WindowKind::Floating
    }

    /// 吸附到某个区域：若是首次吸附，记录 restore 几何。
    pub fn apply_snap(&mut self, zone: SnapZone, output: Rect) {
        if self.kind == WindowKind::Floating {
            self.restore = Some(self.rect);
        }
        self.kind = WindowKind::Snapped(zone);
        self.rect = zone.rect(output);
    }

    /// 吸附最大化（等价于 `SnapZone::Maximized`，单独给出更好读）
    pub fn apply_maximize(&mut self, output: Rect) {
        self.apply_snap(SnapZone::Maximized, output);
    }

    pub fn apply_fullscreen(&mut self, output: Rect) {
        if self.kind == WindowKind::Floating {
            self.restore = Some(self.rect);
        }
        self.kind = WindowKind::Fullscreen;
        self.rect = output;
    }

    /// 取消吸附/最大化/全屏，回到浮动。返回恢复后的几何。
    pub fn detach(&mut self) -> Rect {
        if let Some(restore) = self.restore.take() {
            self.rect = restore;
        }
        self.kind = WindowKind::Floating;
        self.rect
    }

    /// 客户端提交了新尺寸（浮动窗口跟随客户端）
    pub fn set_client_size(&mut self, size: mojia_geom::Size) {
        if self.kind == WindowKind::Floating {
            self.rect = self.rect.with_size(size);
        }
    }

    pub fn move_to(&mut self, loc: mojia_geom::Point) {
        self.rect = self.rect.with_loc(loc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn snap_records_restore_once() {
        let mut m = Managed::new(1, 0, Rect::new(100, 100, 800, 600));

        m.apply_snap(SnapZone::LeftHalf, OUTPUT);
        assert_eq!(m.rect, Rect::new(0, 0, 960, 1080));
        assert_eq!(m.restore, Some(Rect::new(100, 100, 800, 600)));

        // 再吸附到别的区域时，restore 不应被覆盖成半屏几何
        m.apply_snap(SnapZone::RightHalf, OUTPUT);
        assert_eq!(m.restore, Some(Rect::new(100, 100, 800, 600)));
        assert_eq!(m.rect, Rect::new(960, 0, 960, 1080));
    }

    #[test]
    fn detach_restores_geometry() {
        let mut m = Managed::new(1, 0, Rect::new(100, 100, 800, 600));
        m.apply_maximize(OUTPUT);
        assert_eq!(m.rect, OUTPUT);
        assert_eq!(m.detach(), Rect::new(100, 100, 800, 600));
        assert!(m.is_floating());
        assert_eq!(m.restore, None);
    }

    #[test]
    fn client_size_only_affects_floating() {
        let mut m = Managed::new(1, 0, Rect::new(0, 0, 800, 600));
        m.set_client_size(mojia_geom::Size::new(1000, 700));
        assert_eq!(m.rect.size(), mojia_geom::Size::new(1000, 700));

        m.apply_snap(SnapZone::LeftHalf, OUTPUT);
        m.set_client_size(mojia_geom::Size::new(1000, 700));
        assert_eq!(m.rect.size(), mojia_geom::Size::new(960, 1080), "吸附后尺寸由我们决定");
    }
}
