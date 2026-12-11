//! mojia-image-core —— 图片查看/标注的纯逻辑层（零 GTK）。
//!
//! 分工（`docs/24` §5）：
//!
//! - [`geom`]：D4（旋转/翻转的 8 元素群）与它的仿射矩阵。几何被折叠成一个元素，
//!   而不是"op 顺序回放"，这样"旋转→裁切→再旋转"不会切错地方；
//! - [`frame`]：几何状态（`d4` + `crop`）+ 矩形重映射 + 落像素（导出/对照测试）；
//! - [`raster`]：RGBA8 像素缓冲 + 定向/缩放，UI 层只拿它，不碰解码器；
//! - [`decode`]：格式探测 + EXIF orientation + 归一化（**唯一的解码出口**）；
//! - [`view`]：缩放档位 + 平移 + 坐标换算（缩放/平移不产生像素，只产生一个仿射变换）；
//! - [`lod`]：多级降采样的选级数学（实测见 `docs/24` §18.2 ②：5× 缩小一帧 42 ms，
//!   换成接近 1:1 的一级 0.3 ms —— 所以 LOD 是必需项）；
//! - [`nav`]：同目录图片列表与自然序，`←`/`→` 翻页的数据来源；
//! - [`save`]：导出决策（格式/质量/不覆盖原图）与原子写。
//!
//! 界面层（`mojia-viewer`）不直接解码、不算坐标，规则同 `docs/20` §4.6。

pub mod decode;
pub mod doc;
pub mod frame;
pub mod geom;
pub mod lod;
pub mod mark;
pub mod nav;
pub mod raster;
pub mod redact;
pub mod save;
pub mod undo;
pub mod view;

pub use decode::{Format, Loaded, Media};
pub use doc::{Document, Edit};
pub use frame::{Frame, RectI};
pub use geom::D4;
pub use mark::{Color, Mark, MarkBody, MarkId, MarkKind, Point, RectF, RedactStyle};
pub use raster::Raster;
pub use view::{View, Viewport, Zoom};
