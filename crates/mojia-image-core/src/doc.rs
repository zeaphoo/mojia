//! `Document`：源文件 + 元信息 + 几何状态 + 撤销栈。
//!
//! 界面层只调 [`Document::apply`] / `undo` / `redo`，**不自己算几何** ——
//! 规则同 `docs/20` §4.6：语义只在 core 里，`mojia-viewer` 是个壳。
//!
//! V2 只有几何；V3 加标注时会挂到同一个 `Document` 上（`docs/24` §6）。

use std::path::{Path, PathBuf};

use crate::decode::Media;
use crate::frame::{remap_rect, Frame, FrameError, RectI};
use crate::geom::D4;
use crate::mark::{Mark, MarkBody, MarkId, Point, RectF};
use crate::undo::UndoStack;

/// 一次几何编辑（界面上的一个动作）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edit {
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
    /// 成片坐标里的矩形（用户拖出来的裁切框）
    Crop(RectI),
}

impl Edit {
    /// 这个编辑对应的 D4 变换（裁切没有）。
    pub fn as_d4(self) -> Option<D4> {
        match self {
            Edit::RotateCw => Some(D4::new(1, false)),
            Edit::RotateCcw => Some(D4::new(3, false)),
            Edit::FlipH => Some(D4::new(0, true)),
            Edit::FlipV => Some(D4::new(2, true)),
            Edit::Crop(_) => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Edit::RotateCw => "顺时针旋转",
            Edit::RotateCcw => "逆时针旋转",
            Edit::FlipH => "水平翻转",
            Edit::FlipV => "垂直翻转",
            Edit::Crop(_) => "裁切",
        }
    }
}

/// 可撤销的状态快照（几何 + 标注）。
///
/// 为什么连标注一起快照：V3 的标注是"几十个图元"，一份 `Vec<Mark>` 通常几 KB，
/// 快照比"增量记录"简单得多也更不容易错。等标注数量真的大起来（几百个自由笔），
/// 再按 `docs/24` §6.3 换成"几何快照 + 标注增量"的双栈。
#[derive(Clone, PartialEq, Debug, Default)]
struct Snapshot {
    frame: Frame,
    marks: Vec<Mark>,
}

pub struct Document {
    source: PathBuf,
    media: Media,
    state: Snapshot,
    undo: UndoStack<Snapshot>,
    /// 拖动期间的"变更前"快照：拖动中的几十次更新只入栈一次（合并）
    pending: Option<Snapshot>,
    next_mark_id: MarkId,
}

impl Document {
    pub fn new(source: PathBuf, media: Media) -> Self {
        Self {
            source,
            media,
            state: Snapshot {
                frame: Frame::IDENTITY,
                marks: Vec::new(),
            },
            undo: UndoStack::new(),
            pending: None,
            next_mark_id: 1,
        }
    }

    pub fn source(&self) -> &Path {
        &self.source
    }

    pub fn media(&self) -> &Media {
        &self.media
    }

    pub fn frame(&self) -> Frame {
        self.state.frame
    }

    pub fn marks(&self) -> &[Mark] {
        &self.state.marks
    }

    pub fn mark(&self, id: MarkId) -> Option<&Mark> {
        self.state.marks.iter().find(|mark| mark.id == id)
    }

    /// base 空间尺寸（解码出来的像素尺寸，EXIF 已烧进去）。
    pub fn base_size(&self) -> (u32, u32) {
        self.media
            .display_size()
            .or(self.media.stored)
            .unwrap_or((1, 1))
    }

    /// 成片尺寸。
    pub fn size(&self) -> (u32, u32) {
        self.state.frame.size(self.base_size())
    }

    /// 已定向空间里的裁切（导出/命中测试用）。
    pub fn crop_in(&self) -> RectI {
        self.state.frame.crop_in(self.base_size())
    }

    /// 应用一个编辑。返回 `true` 表示真的变了（没变成不压栈）。
    ///
    /// **标注跟着几何走**（§6.2 第 2 条）：旋转/翻转按 D4 重映射每个点，
    /// 裁切则平移 + 丢掉完全在框外的 —— 所以"先画后裁"与"先裁后画"结果一致。
    pub fn apply(&mut self, edit: Edit) -> Result<bool, FrameError> {
        let base = self.base_size();
        let before = self.state.clone();
        match edit {
            Edit::Crop(selection) => {
                let next = self.state.frame.cropped(selection, base)?;
                // 裁切：成片原点平移，框外的标注丢掉
                let area = RectF::new(0.0, 0.0, f64::from(selection.w), f64::from(selection.h));
                for mark in self.state.marks.iter_mut() {
                    mark.translate(-f64::from(selection.x), -f64::from(selection.y));
                }
                self.state.marks.retain(|mark| mark.visible_in(&area));
                self.state.frame = next;
            }
            other => {
                let d4 = other.as_d4().expect("每个几何编辑都有 D4");
                let map = self.final_remap(base, d4);
                for mark in self.state.marks.iter_mut() {
                    mark.map_point(&map);
                }
                self.state.frame = self.state.frame.then(d4, base);
            }
        }
        if self.state == before {
            return Ok(false);
        }
        self.record(before);
        Ok(true)
    }

    /// 成片坐标在 `d4` 变换前后的映射（老成片 → 新成片）。
    fn final_remap(&self, base: (u32, u32), d4: D4) -> impl Fn(Point) -> Point {
        let crop = self.state.frame.crop_in(base);
        let oriented = self.state.frame.oriented(base);
        let new_crop = remap_rect(crop, oriented, d4);
        let (ow, oh) = (f64::from(oriented.0), f64::from(oriented.1));
        let (nw, nh) = d4.size_of(oriented.0, oriented.1);
        let (nw, nh) = (f64::from(nw), f64::from(nh));
        move |p: Point| {
            let (u, v) = (
                (f64::from(crop.x) + p.x) / ow,
                (f64::from(crop.y) + p.y) / oh,
            );
            let (mu, mv) = d4.map_unit((u, v));
            Point::new(
                mu * nw - f64::from(new_crop.x),
                mv * nh - f64::from(new_crop.y),
            )
        }
    }

    // ---- 标注 ----

    /// 加一个标注（压一次撤销）。
    pub fn add_mark(&mut self, body: MarkBody) -> MarkId {
        let before = self.state.clone();
        let id = self.next_mark_id;
        self.next_mark_id += 1;
        self.state.marks.push(Mark { id, body });
        self.record(before);
        id
    }

    /// 改一个标注（拖动期间不会每动一下就压栈，见 [`Document::begin_marks`]）。
    pub fn update_mark(&mut self, id: MarkId, body: MarkBody) -> bool {
        let Some(index) = self.state.marks.iter().position(|mark| mark.id == id) else {
            return false;
        };
        if self.state.marks[index].body == body {
            return false;
        }
        let before = self.state.clone();
        self.state.marks[index].body = body;
        self.record(before);
        true
    }

    /// 整体替换一个标注（拖动时更方便：先 `mark(id)` 克隆再改再写回）。
    pub fn replace_mark(&mut self, mark: Mark) -> bool {
        self.update_mark(mark.id, mark.body)
    }

    pub fn remove_mark(&mut self, id: MarkId) -> bool {
        let Some(index) = self.state.marks.iter().position(|mark| mark.id == id) else {
            return false;
        };
        let before = self.state.clone();
        self.state.marks.remove(index);
        self.record(before);
        true
    }

    /// 拖动开始：记下"变更前"，期间的所有修改合并成一步。
    pub fn begin_marks(&mut self) {
        if self.pending.is_none() {
            self.pending = Some(self.state.clone());
        }
    }

    /// 拖动结束：确实变了才真的入栈（没变就丢掉这次记录）。
    pub fn end_marks(&mut self) {
        if let Some(before) = self.pending.take() {
            if before != self.state {
                self.undo.record(before);
            }
        }
    }

    pub fn is_marking(&self) -> bool {
        self.pending.is_some()
    }

    fn record(&mut self, before: Snapshot) {
        // 拖动期间由 `begin_marks` 统一记账，这里不重复入栈
        if self.pending.is_none() {
            self.undo.record(before);
        }
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn undo(&mut self) -> bool {
        let current = self.state.clone();
        match self.undo.undo(current) {
            Some(previous) => {
                self.state = previous;
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        let current = self.state.clone();
        match self.undo.redo(current) {
            Some(next) => {
                self.state = next;
                true
            }
            None => false,
        }
    }

    /// 有未"保存"的改动吗（几何已经不是原样）。
    ///
    /// 注意：撤销回到原样之后这里会变回 `false` —— 这是对的（用户确实没改）。
    pub fn is_modified(&self) -> bool {
        !self.state.frame.is_identity() || !self.state.marks.is_empty()
    }

    pub fn undo_depth(&self) -> (usize, usize) {
        self.undo.depth()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Format;

    fn media(size: (u32, u32)) -> Media {
        Media {
            path: PathBuf::from("/photos/a.jpg"),
            file_size: 1024,
            format: Format::Jpeg,
            stored: Some(size),
            orientation: D4::IDENTITY,
        }
    }

    fn document(size: (u32, u32)) -> Document {
        Document::new(PathBuf::from("/photos/a.jpg"), media(size))
    }

    /// 不变量④：撤销/重做之后 `Frame` 必须逐字段回到原值。
    #[test]
    fn undo_redo_restores_the_frame_exactly() {
        let mut doc = document((100, 80));
        let start = doc.frame();
        let states = {
            let mut states = Vec::new();
            doc.apply(Edit::RotateCw).expect("转");
            states.push(doc.frame());
            doc.apply(Edit::Crop(RectI::new(10, 10, 40, 30)))
                .expect("裁");
            states.push(doc.frame());
            doc.apply(Edit::FlipH).expect("翻");
            states.push(doc.frame());
            states
        };
        // 全部撤销
        assert!(doc.undo());
        assert!(doc.undo());
        assert!(doc.undo());
        assert_eq!(doc.frame(), start);
        assert!(!doc.can_undo());
        assert!(!doc.is_modified());
        // 全部重做
        for want in &states {
            assert!(doc.redo());
            assert_eq!(doc.frame(), *want);
        }
        assert!(!doc.can_redo());
        assert!(doc.is_modified());
    }

    /// 转四次回到原样，`is_modified` 也要跟着变回 false。
    #[test]
    fn four_rotations_return_to_identity() {
        let mut doc = document((60, 40));
        for _ in 0..4 {
            assert!(doc.apply(Edit::RotateCw).expect("转"));
        }
        assert_eq!(doc.frame(), Frame::IDENTITY);
        assert!(!doc.is_modified());
        // 但历史还在：可以一路撤销回去
        assert_eq!(doc.undo_depth().0, 4);
    }

    /// "旋转 → 裁切 → 再旋转"之后，成片尺寸与裁切始终自洽（不变量①）。
    #[test]
    fn rotate_crop_rotate_keeps_the_frame_consistent() {
        let mut doc = document((100, 80));
        doc.apply(Edit::RotateCw).expect("转"); // 80×100
        assert_eq!(doc.size(), (80, 100));
        doc.apply(Edit::Crop(RectI::new(10, 20, 40, 50)))
            .expect("裁");
        assert_eq!(doc.size(), (40, 50));
        doc.apply(Edit::RotateCw).expect("再转"); // 50×40
        assert_eq!(doc.size(), (50, 40));
        let base = doc.base_size();
        assert_eq!(doc.frame().size(base), doc.frame().crop_in(base).size());
        // 裁切仍在已定向空间内
        let oriented = doc.frame().oriented(base);
        let crop = doc.crop_in();
        assert!(crop.x >= 0 && crop.y >= 0);
        assert!(crop.right() <= oriented.0 as i32 && crop.bottom() <= oriented.1 as i32);
    }

    /// 裁切框是**成片坐标**：裁两次是"在已裁的图上再裁"。
    #[test]
    fn crop_then_crop_is_relative_to_the_crop() {
        let mut doc = document((100, 100));
        doc.apply(Edit::Crop(RectI::new(10, 10, 60, 60)))
            .expect("一次");
        doc.apply(Edit::Crop(RectI::new(5, 5, 20, 20)))
            .expect("二次");
        assert_eq!(doc.crop_in(), RectI::new(15, 15, 20, 20));
        assert_eq!(doc.size(), (20, 20));
    }

    #[test]
    fn empty_crop_is_an_error_and_changes_nothing() {
        let mut doc = document((50, 50));
        assert!(doc.apply(Edit::Crop(RectI::new(4, 4, 0, 10))).is_err());
        assert_eq!(doc.frame(), Frame::IDENTITY);
        assert!(!doc.can_undo());
    }

    /// 撤销之后再编辑，redo 分支要消失（所有编辑器的共同行为）。
    // ---- 标注（V3）----
    use crate::mark::{Color, Mark, MarkBody, Point, RectF};

    const RED: Color = Color::rgb(0xe5, 0x39, 0x35);

    fn line_at(from: (f64, f64), to: (f64, f64)) -> MarkBody {
        MarkBody::Line {
            from: Point::new(from.0, from.1),
            to: Point::new(to.0, to.1),
            width: 4.0,
            color: RED,
            arrow: false,
        }
    }

    #[test]
    fn add_update_remove_marks_are_undoable() {
        let mut doc = document((100, 80));
        let id = doc.add_mark(line_at((10.0, 10.0), (20.0, 20.0)));
        assert_eq!(doc.marks().len(), 1);
        assert_eq!(doc.marks()[0].id, id);
        assert!(doc.is_modified());

        assert!(doc.update_mark(id, line_at((50.0, 50.0), (60.0, 60.0))));
        assert_eq!(doc.marks()[0].bbox().x, 48.0);

        assert!(doc.remove_mark(id));
        assert_eq!(doc.marks().len(), 0);
        assert!(!doc.is_modified(), "标注删完就不算改动");
        assert_eq!(doc.undo_depth().0, 3);

        doc.undo();
        assert_eq!(doc.marks().len(), 1);
        doc.undo();
        assert_eq!(doc.marks()[0].bbox().x, 8.0, "回到第一次的位置");
        doc.undo();
        assert!(doc.marks().is_empty());
    }

    /// 拖动合并：`begin_marks`…多次更新…`end_marks` 只产生**一步**撤销。
    #[test]
    fn dragging_marks_merges_into_one_undo_step() {
        let mut doc = document((100, 80));
        let id = doc.add_mark(line_at((10.0, 10.0), (20.0, 20.0)));
        let depth = doc.undo_depth().0;

        doc.begin_marks();
        for step in 1..=20 {
            let offset = f64::from(step);
            doc.update_mark(id, line_at((10.0 + offset, 10.0), (20.0 + offset, 20.0)));
        }
        doc.end_marks();
        assert_eq!(doc.undo_depth().0, depth + 1, "20 次更新只能算一步");
        assert_eq!(doc.marks()[0].bbox().x, 28.0);

        doc.undo();
        assert_eq!(doc.marks()[0].bbox().x, 8.0, "撤销一次回到拖动前");
    }

    /// 拖动没真的改动 → 不该留下空撤销步。
    #[test]
    fn empty_drag_leaves_no_undo_step() {
        let mut doc = document((100, 80));
        doc.add_mark(line_at((10.0, 10.0), (20.0, 20.0)));
        let depth = doc.undo_depth().0;
        doc.begin_marks();
        doc.end_marks();
        assert_eq!(doc.undo_depth().0, depth);
    }

    /// §6.2 第 2 条：标注活在**成片空间**，几何一变就跟着重映射。
    ///
    /// 判据用"同一个物理位置"：100×80 的图上，成片坐标 (10,10) 顺时针转 90° 之后
    /// 应该落到 (70,10)（`map_unit` 直接算：u=0.1,v=0.125 → (1-v,u)=(0.875,0.1)
    /// → 新空间 80×100 → (70,10)）。
    #[test]
    fn marks_follow_the_geometry() {
        let mut doc = document((100, 80));
        let id = doc.add_mark(MarkBody::Badge {
            at: Point::new(10.0, 10.0),
            radius: 6.0,
            text: "1".into(),
            bg: RED,
        });
        doc.apply(Edit::RotateCw).expect("转");
        match &doc.mark(id).expect("还在").body {
            MarkBody::Badge { at, .. } => {
                assert!((at.x - 70.0).abs() < 1e-6, "{at:?}");
                assert!((at.y - 10.0).abs() < 1e-6, "{at:?}");
            }
            other => panic!("类型变了：{other:?}"),
        }
        // 再转回去，位置复原
        doc.apply(Edit::RotateCcw).expect("转回");
        match &doc.mark(id).expect("还在").body {
            MarkBody::Badge { at, .. } => {
                assert!((at.x - 10.0).abs() < 1e-6, "{at:?}");
                assert!((at.y - 10.0).abs() < 1e-6, "{at:?}");
            }
            other => panic!("类型变了：{other:?}"),
        }
    }

    /// 裁切：框内的标注平移，完全在框外的丢掉，压线的留下。
    #[test]
    fn crop_translates_and_drops_marks() {
        let mut doc = document((100, 100));
        let inside = doc.add_mark(line_at((10.0, 10.0), (20.0, 20.0)));
        let straddle = doc.add_mark(line_at((45.0, 45.0), (60.0, 60.0)));
        let outside = doc.add_mark(line_at((90.0, 90.0), (95.0, 95.0)));
        doc.apply(Edit::Crop(RectI::new(5, 5, 50, 50))).expect("裁");

        assert_eq!(doc.marks().len(), 2, "框外那个应该被丢掉");
        assert!(doc.mark(outside).is_none());
        assert!(doc.mark(straddle).is_some(), "压线的要留");
        match &doc.mark(inside).expect("还在").body {
            MarkBody::Line { from, .. } => {
                assert!((from.x - 5.0).abs() < 1e-6, "{from:?}");
                assert!((from.y - 5.0).abs() < 1e-6, "{from:?}");
            }
            other => panic!("类型变了：{other:?}"),
        }
        // 撤销裁切：标注位置也要回来（快照里带着标注）
        doc.undo();
        assert_eq!(doc.marks().len(), 3);
        match &doc.mark(inside).expect("还在").body {
            MarkBody::Line { from, .. } => assert!((from.x - 10.0).abs() < 1e-6),
            other => panic!("类型变了：{other:?}"),
        }
    }

    /// 矩形标注在旋转后仍是轴对齐矩形（D4 的性质），面积不变。
    #[test]
    fn box_marks_stay_axis_aligned_after_rotation() {
        let mut doc = document((100, 80));
        let id = doc.add_mark(MarkBody::Box {
            rect: RectF::new(10.0, 20.0, 30.0, 40.0),
            width: 2.0,
            color: RED,
            ellipse: false,
            fill: None,
        });
        doc.apply(Edit::RotateCw).expect("转");
        let mark: &Mark = doc.mark(id).expect("还在");
        match &mark.body {
            MarkBody::Box { rect, .. } => {
                assert!((rect.w - 40.0).abs() < 1e-6, "宽高互换：{rect:?}");
                assert!((rect.h - 30.0).abs() < 1e-6, "{rect:?}");
            }
            other => panic!("类型变了：{other:?}"),
        }
    }

    #[test]
    fn editing_after_undo_drops_redo() {
        let mut doc = document((40, 30));
        doc.apply(Edit::RotateCw).expect("转");
        doc.undo();
        assert!(doc.can_redo());
        doc.apply(Edit::FlipV).expect("翻");
        assert!(!doc.can_redo());
    }
}
