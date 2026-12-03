//! 会话模型：窗口 → 横排标签条（标签 + 标签组）→ 分屏树。
//!
//! 三个必须守住的不变量（[`Session::validate`]，都有测试）：
//!
//! 1. 标签条里每个 `TabId` 出现**恰好一次**；分屏树的每个叶子都指向存在的标签；
//! 2. 组的 `tabs` 非空（空组不该被写进会话）；
//! 3. 分屏比例在 `0.1..=0.9`（拖到边是**折叠**，不靠 0/1 表达）。
//!
//! 会话文件的坏数据必须能被发现：加载时先 `validate`，失败就改名 `session.json.bad`
//! 再开空白会话 —— 绝不静默丢（docs/21 §6）。

use serde::{Deserialize, Serialize};

pub type TabId = u64;
pub type GroupId = u64;

/// 允许的最小/最大分屏比例
pub const MIN_RATIO: f64 = 0.1;
pub const MAX_RATIO: f64 = 0.9;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub windows: Vec<Window>,
    /// 当前窗口在 `windows` 里的下标
    #[serde(default)]
    pub active: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub tabs: TabStrip,
    pub panes: PaneNode,
    /// 当前聚焦的标签（必须在标签条里）
    pub focus: TabId,
    #[serde(default)]
    pub sidebar: Sidebar,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TabStrip {
    pub items: Vec<StripItem>,
}

/// 横排标签条上的一项：要么是标签，要么是一个组（组在条上的位置 = 它的锚点）
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StripItem {
    Tab(Tab),
    Group(TabGroup),
}

/// 标签组：**只有两级**（组 → 标签），不做嵌套组（docs/21 §5.4）
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabGroup {
    pub id: GroupId,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub color: GroupColor,
    #[serde(default)]
    pub collapsed: bool,
    pub tabs: Vec<Tab>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupColor {
    #[default]
    Grey,
    Blue,
    Red,
    Yellow,
    Green,
    Pink,
}

impl GroupColor {
    /// UI 用的颜色（标签组色片/圆点）；取自 GNOME 调色板，深浅色下都能看清
    pub fn hex(self) -> &'static str {
        match self {
            Self::Grey => "#9a9996",
            Self::Blue => "#3584e4",
            Self::Red => "#e01b24",
            Self::Yellow => "#e5a50a",
            Self::Green => "#33d17a",
            Self::Pink => "#f66151",
        }
    }

    pub fn all() -> [Self; 6] {
        [
            Self::Grey,
            Self::Blue,
            Self::Red,
            Self::Yellow,
            Self::Green,
            Self::Pink,
        ]
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Grey => "grey",
            Self::Blue => "blue",
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Pink => "pink",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub muted: bool,
    /// 休眠（view 已销毁，只剩元数据）
    #[serde(default)]
    pub discarded: bool,
}

impl Tab {
    pub fn new(id: TabId, url: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id,
            url: url.into(),
            title: title.into(),
            pinned: false,
            muted: false,
            discarded: false,
        }
    }

    /// 标签上显示的文字：标题 → 主机名 → URL
    pub fn display_title(&self) -> String {
        if !self.title.trim().is_empty() {
            return self.title.clone();
        }
        host_of(&self.url).unwrap_or_else(|| self.url.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PaneNode {
    Leaf(TabId),
    Split {
        axis: Axis,
        ratio: f64,
        a: Box<PaneNode>,
        b: Box<PaneNode>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// 左右分割（竖线）
    Horizontal,
    /// 上下分割（横线）
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sidebar {
    pub visible: bool,
    pub panel: Panel,
    pub side: Side,
    pub width: i32,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            visible: false,
            panel: Panel::Bookmarks,
            side: Side::Left,
            width: 260,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
    #[default]
    Bookmarks,
    Downloads,
    History,
    Notes,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    #[default]
    Left,
    Right,
}

impl TabStrip {
    /// 标签条上所有标签（组内也算），按显示顺序
    pub fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.items.iter().flat_map(|item| match item {
            StripItem::Tab(tab) => std::slice::from_ref(tab).iter(),
            StripItem::Group(group) => group.tabs.iter(),
        })
    }

    pub fn len(&self) -> usize {
        self.tabs().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn contains(&self, id: TabId) -> bool {
        self.tabs().any(|t| t.id == id)
    }

    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs().find(|t| t.id == id)
    }

    pub fn first_id(&self) -> Option<TabId> {
        self.tabs().next().map(|t| t.id)
    }
}

impl Window {
    /// 只有一个标签、没有分屏的窗口
    pub fn single(url: impl Into<String>, title: impl Into<String>) -> Self {
        let tab = Tab::new(1, url, title);
        let id = tab.id;
        Self {
            tabs: TabStrip {
                items: vec![StripItem::Tab(tab)],
            },
            panes: PaneNode::Leaf(id),
            focus: id,
            sidebar: Sidebar::default(),
        }
    }
}

impl Session {
    /// 起始页（无会话文件时用）
    pub fn start_page() -> Self {
        Self {
            windows: vec![Window::single("mojia://start", "起始页")],
            active: 0,
        }
    }

    /// 校验不变量；返回人能读的错误列表
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();

        if self.windows.is_empty() {
            errors.push("会话里没有窗口".to_string());
        }
        if !self.windows.is_empty() && self.active >= self.windows.len() {
            errors.push(format!(
                "active={} 超出窗口数 {}",
                self.active,
                self.windows.len()
            ));
        }

        for (wi, window) in self.windows.iter().enumerate() {
            let mut ids: Vec<TabId> = Vec::new();
            for tab in window.tabs.tabs() {
                if ids.contains(&tab.id) {
                    errors.push(format!("窗口 {wi}：标签 id {} 重复", tab.id));
                }
                ids.push(tab.id);
            }
            for (gi, item) in window.tabs.items.iter().enumerate() {
                if let StripItem::Group(group) = item {
                    if group.tabs.is_empty() {
                        errors.push(format!("窗口 {wi}：第 {gi} 项是空标签组"));
                    }
                }
            }
            if !window.tabs.contains(window.focus) {
                errors.push(format!(
                    "窗口 {wi}：focus={} 不在标签条里",
                    window.focus
                ));
            }

            let mut leaves = Vec::new();
            collect_leaves(&window.panes, &mut leaves);
            if leaves.is_empty() {
                errors.push(format!("窗口 {wi}：分屏树没有叶子"));
            }
            for leaf in leaves {
                if !window.tabs.contains(leaf) {
                    errors.push(format!("窗口 {wi}：分屏叶子指向不存在的标签 {leaf}"));
                }
            }
            check_ratios(wi, &window.panes, &mut errors);
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

fn collect_leaves(node: &PaneNode, out: &mut Vec<TabId>) {
    match node {
        PaneNode::Leaf(id) => out.push(*id),
        PaneNode::Split { a, b, .. } => {
            collect_leaves(a, out);
            collect_leaves(b, out);
        }
    }
}

fn check_ratios(wi: usize, node: &PaneNode, errors: &mut Vec<String>) {
    match node {
        PaneNode::Leaf(_) => {}
        PaneNode::Split { ratio, a, b, .. } => {
            if !(MIN_RATIO..=MAX_RATIO).contains(ratio) {
                errors.push(format!("窗口 {wi}：分屏比例 {ratio} 越界"));
            }
            check_ratios(wi, a, errors);
            check_ratios(wi, b, errors);
        }
    }
}

/// `https://a.b/c` → `a.b`（标签没标题时的兜底显示）
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// 外壳持久化用的**最小快照**：只有窗口、标签、当前标签。
///
/// 为什么不直接存完整的 [`Session`]：W1 的外壳还没有标签组/分屏（那是 W2/W3），
/// 存一个"外壳能理解的结构"比存一个"外壳大半字段都要丢掉的模型"诚实。
/// W2 接标签组时把这里换成完整模型 + 一个 `migrate` 函数即可。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub windows: Vec<WindowSnapshot>,
    #[serde(default)]
    pub active: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowSnapshot {
    pub tabs: Vec<TabSnapshot>,
    #[serde(default)]
    pub active: usize,
    /// 标签组：成员用 `tabs` 的**下标**存（引擎的 TabId 每次启动都不一样）
    #[serde(default)]
    pub groups: Vec<GroupSnapshot>,
    /// 左右分屏（两栏，W3）
    #[serde(default)]
    pub split: Option<SplitSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplitSnapshot {
    pub left: usize,
    pub right: usize,
    #[serde(default = "default_ratio")]
    pub ratio: f64,
    #[serde(default)]
    pub focus_right: bool,
}

fn default_ratio() -> f64 {
    crate::splitview::DEFAULT_RATIO
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GroupSnapshot {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub color: GroupColor,
    #[serde(default)]
    pub collapsed: bool,
    pub tabs: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TabSnapshot {
    pub url: String,
    #[serde(default)]
    pub title: String,
}

impl SessionSnapshot {
    pub fn from_single(url: impl Into<String>) -> Self {
        Self {
            windows: vec![WindowSnapshot {
                tabs: vec![TabSnapshot {
                    url: url.into(),
                    title: String::new(),
                }],
                active: 0,
                groups: Vec::new(),
                split: None,
            }],
            active: 0,
        }
    }

    /// 校验"恢复时不会炸"的最小条件
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.windows.is_empty() {
            errors.push("会话里没有窗口".to_string());
        }
        if !self.windows.is_empty() && self.active >= self.windows.len() {
            errors.push(format!(
                "active={} 超出窗口数 {}",
                self.active,
                self.windows.len()
            ));
        }
        for (wi, window) in self.windows.iter().enumerate() {
            if window.tabs.is_empty() {
                errors.push(format!("窗口 {wi} 没有任何标签"));
            }
            if !window.tabs.is_empty() && window.active >= window.tabs.len() {
                errors.push(format!(
                    "窗口 {wi} 的 active={} 超出标签数 {}",
                    window.active,
                    window.tabs.len()
                ));
            }
            for (ti, tab) in window.tabs.iter().enumerate() {
                if tab.url.trim().is_empty() {
                    errors.push(format!("窗口 {wi} 的第 {ti} 个标签没有 URL"));
                }
            }
            if let Some(split) = &window.split {
                if split.left >= window.tabs.len() || split.right >= window.tabs.len() {
                    errors.push(format!(
                        "窗口 {wi}：分屏下标越界（{} / {}，共 {} 个标签）",
                        split.left,
                        split.right,
                        window.tabs.len()
                    ));
                } else if split.left == split.right {
                    errors.push(format!("窗口 {wi}：分屏两栏是同一个标签"));
                }
                if !(crate::splitview::MIN_RATIO..=crate::splitview::MAX_RATIO).contains(&split.ratio)
                {
                    errors.push(format!("窗口 {wi}：分屏比例 {} 越界", split.ratio));
                }
            }

            for (gi, group) in window.groups.iter().enumerate() {
                if group.tabs.is_empty() {
                    errors.push(format!("窗口 {wi}：第 {gi} 个标签组没有成员"));
                }
                for index in &group.tabs {
                    if *index >= window.tabs.len() {
                        errors.push(format!(
                            "窗口 {wi}：第 {gi} 个标签组的成员下标 {index} 越界"
                        ));
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(|w| w.tabs.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_page_is_valid() {
        Session::start_page().validate().unwrap();
    }

    #[test]
    fn serde_roundtrip() {
        let session = Session::start_page();
        let json = serde_json::to_string_pretty(&session).unwrap();
        let back: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(session, back);
    }

    #[test]
    fn serde_tolerates_missing_optional_fields() {
        let json = r#"{"windows":[{"tabs":{"items":[{"Tab":{"id":1,"url":"https://a.b"}}]},
                        "panes":{"Leaf":1},"focus":1}]}"#;
        let session: Session = serde_json::from_str(json).unwrap();
        session.validate().unwrap();
    }

    #[test]
    fn duplicate_tab_ids_are_caught() {
        let mut session = Session::start_page();
        let dup = session.windows[0].tabs.items[0].clone();
        session.windows[0].tabs.items.push(dup);
        let errors = session.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("重复")), "{errors:?}");
    }

    #[test]
    fn dangling_pane_leaf_is_caught() {
        let mut session = Session::start_page();
        session.windows[0].panes = PaneNode::Leaf(999);
        let errors = session.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("不存在")), "{errors:?}");
    }

    #[test]
    fn bad_ratio_is_caught() {
        let mut session = Session::start_page();
        session.windows[0].panes = PaneNode::Split {
            axis: Axis::Horizontal,
            ratio: 0.0,
            a: Box::new(PaneNode::Leaf(1)),
            b: Box::new(PaneNode::Leaf(1)),
        };
        let errors = session.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("比例")), "{errors:?}");
    }

    #[test]
    fn empty_group_is_caught() {
        let mut session = Session::start_page();
        session.windows[0].tabs.items.push(StripItem::Group(TabGroup {
            id: 7,
            name: Some("空".into()),
            color: GroupColor::Blue,
            collapsed: false,
            tabs: Vec::new(),
        }));
        let errors = session.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("空标签组")), "{errors:?}");
    }

    #[test]
    fn focus_must_exist() {
        let mut session = Session::start_page();
        session.windows[0].focus = 42;
        let errors = session.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("focus")), "{errors:?}");
    }

    #[test]
    fn group_tabs_count_as_strip_tabs() {
        let mut session = Session::start_page();
        let group = TabGroup {
            id: 3,
            name: None,
            color: GroupColor::Green,
            collapsed: true,
            tabs: vec![Tab::new(2, "https://b.c", "B")],
        };
        session.windows[0].tabs.items.push(StripItem::Group(group));
        session.validate().unwrap();
        assert_eq!(session.windows[0].tabs.len(), 2);
        assert!(session.windows[0].tabs.contains(2));
    }

    #[test]
    fn snapshot_roundtrip() {
        let snapshot = SessionSnapshot::from_single("https://a.b/");
        let json = serde_json::to_string(&snapshot).unwrap();
        let back: SessionSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(snapshot, back);
        back.validate().unwrap();
    }

    #[test]
    fn snapshot_with_groups_roundtrip() {
        let snapshot = SessionSnapshot {
            windows: vec![WindowSnapshot {
                tabs: vec![
                    TabSnapshot { url: "https://a.b/".into(), title: "A".into() },
                    TabSnapshot { url: "https://c.d/".into(), title: "C".into() },
                ],
                active: 0,
                groups: vec![GroupSnapshot {
                    name: Some("工作".into()),
                    color: GroupColor::Pink,
                    collapsed: true,
                    tabs: vec![0, 1],
                }],
                split: None,
            }],
            active: 0,
        };
        snapshot.validate().unwrap();
        let json = serde_json::to_string(&snapshot).unwrap();
        let back: SessionSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(snapshot, back);
    }

    #[test]
    fn snapshot_with_split_roundtrip_and_validation() {
        let mut snapshot = SessionSnapshot {
            windows: vec![WindowSnapshot {
                tabs: vec![
                    TabSnapshot { url: "https://a.b/".into(), title: "A".into() },
                    TabSnapshot { url: "https://c.d/".into(), title: "C".into() },
                ],
                active: 1,
                groups: Vec::new(),
                split: Some(SplitSnapshot {
                    left: 0,
                    right: 1,
                    ratio: 0.35,
                    focus_right: true,
                }),
            }],
            active: 0,
        };
        snapshot.validate().unwrap();
        let json = serde_json::to_string(&snapshot).unwrap();
        let back: SessionSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(snapshot, back);

        // 下标越界
        snapshot.windows[0].split = Some(SplitSnapshot {
            left: 0,
            right: 9,
            ratio: 0.5,
            focus_right: false,
        });
        assert!(snapshot.validate().is_err());

        // 同一个标签占两栏
        snapshot.windows[0].split = Some(SplitSnapshot {
            left: 0,
            right: 0,
            ratio: 0.5,
            focus_right: false,
        });
        assert!(snapshot.validate().is_err());

        // 比例越界
        snapshot.windows[0].split = Some(SplitSnapshot {
            left: 0,
            right: 1,
            ratio: 0.95,
            focus_right: false,
        });
        assert!(snapshot.validate().is_err());
    }

    #[test]
    fn snapshot_rejects_group_index_out_of_range() {
        let mut snapshot = SessionSnapshot::from_single("https://a.b/");
        snapshot.windows[0].groups.push(GroupSnapshot {
            name: None,
            color: GroupColor::Blue,
            collapsed: false,
            tabs: vec![3],
        });
        assert!(snapshot.validate().is_err());
    }

    #[test]
    fn snapshot_rejects_bad_shape() {
        let mut snapshot = SessionSnapshot::from_single("https://a.b/");
        snapshot.active = 3;
        assert!(snapshot.validate().is_err());

        let mut snapshot = SessionSnapshot::from_single("https://a.b/");
        snapshot.windows[0].tabs.clear();
        assert!(snapshot.validate().is_err());

        let mut snapshot = SessionSnapshot::from_single("   ");
        snapshot.windows[0].active = 0;
        assert!(snapshot.validate().is_err());
    }

    #[test]
    fn group_colors_have_hex_and_all_six() {
        for color in GroupColor::all() {
            assert!(color.hex().starts_with('#'));
            assert_eq!(color.hex().len(), 7);
            assert!(!color.name().is_empty());
        }
        assert_eq!(GroupColor::all().len(), 6);
    }

    #[test]
    fn display_title_falls_back_to_host() {
        let mut tab = Tab::new(1, "https://example.com/x?y", "");
        assert_eq!(tab.display_title(), "example.com");
        tab.title = "Example".into();
        assert_eq!(tab.display_title(), "Example");
    }
}
