//! 标签组（横排版）：组 → 标签，**只有两级**。
//!
//! 这个模块只做"顺序与状态"这一件事，不碰 GTK：
//! 给定"标签的真实顺序"（`order`，就是标签条上一维的顺序），算出标签条应该长什么样
//! （[`StripEntry`]：普通标签 / 组头 / 组成员标签），以及增删改的语义。
//!
//! 几条定死的规则（都有测试）：
//!
//! 1. 组在标签条上的位置 = 它**第一个成员**在 `order` 里的位置；
//! 2. 折叠的组只出组头（成员标签不占位置），展开的组先出组头、再出成员；
//! 3. 组里**没有标签**时自动删除（允许"一个标签的组"，和 Chrome 一致）；
//! 4. 关标签/关组之后必须 `retain()` 一次，别让组里挂着已死的 id。

use serde::{Deserialize, Serialize};

use crate::session::GroupColor;

pub type GroupId = u64;
pub type TabId = u64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabGroup {
    pub id: GroupId,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub color: GroupColor,
    #[serde(default)]
    pub collapsed: bool,
    pub tabs: Vec<TabId>,
}

impl TabGroup {
    /// 显示名：没起名就用 `组 N`
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("组 {}", self.id))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StripEntry {
    Tab(TabId),
    /// 组头（点它折叠/展开）。`tabs` 是组内还活着的成员，按 `order` 排。
    Group {
        id: GroupId,
        color: GroupColor,
        name: String,
        collapsed: bool,
        tabs: Vec<TabId>,
    },
}

impl StripEntry {
    pub fn is_group(&self) -> bool {
        matches!(self, Self::Group { .. })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Groups {
    #[serde(default)]
    pub groups: Vec<TabGroup>,
    #[serde(default)]
    next_id: GroupId,
}

impl Groups {
    pub fn new() -> Self {
        Self {
            groups: Vec::new(),
            next_id: 1,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn len(&self) -> usize {
        self.groups.len()
    }

    pub fn get(&self, id: GroupId) -> Option<&TabGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    fn get_mut(&mut self, id: GroupId) -> Option<&mut TabGroup> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    pub fn group_of(&self, tab: TabId) -> Option<GroupId> {
        self.groups
            .iter()
            .find(|g| g.tabs.contains(&tab))
            .map(|g| g.id)
    }

    /// 新建组：把 `tabs` 里不在任何组里的标签装进去（按给定顺序）。
    /// 返回 `None` 表示没有可用标签。
    pub fn create(&mut self, tabs: &[TabId], color: Option<GroupColor>) -> Option<GroupId> {
        let fresh: Vec<TabId> = tabs
            .iter()
            .copied()
            .filter(|tab| self.group_of(*tab).is_none())
            .collect();
        if fresh.is_empty() {
            return None;
        }

        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let color = color.unwrap_or_else(|| {
            const PALETTE: [GroupColor; 6] = [
                GroupColor::Blue,
                GroupColor::Green,
                GroupColor::Yellow,
                GroupColor::Red,
                GroupColor::Pink,
                GroupColor::Grey,
            ];
            PALETTE[(id as usize - 1) % PALETTE.len()]
        });
        self.groups.push(TabGroup {
            id,
            name: None,
            color,
            collapsed: false,
            tabs: fresh,
        });
        Some(id)
    }

    pub fn add(&mut self, group: GroupId, tab: TabId) -> bool {
        if self.group_of(tab).is_some() {
            return false;
        }
        match self.get_mut(group) {
            Some(g) => {
                g.tabs.push(tab);
                true
            }
            None => false,
        }
    }

    /// 从组里摘掉一个标签（被"拖出组"或标签被关掉时调）
    pub fn remove_tab(&mut self, tab: TabId) {
        for group in &mut self.groups {
            group.tabs.retain(|t| *t != tab);
        }
        self.auto_dissolve();
    }

    pub fn toggle_collapsed(&mut self, group: GroupId) -> Option<bool> {
        let g = self.get_mut(group)?;
        g.collapsed = !g.collapsed;
        Some(g.collapsed)
    }

    pub fn set_name(&mut self, group: GroupId, name: Option<&str>) {
        if let Some(g) = self.get_mut(group) {
            g.name = name
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty());
        }
    }

    pub fn set_color(&mut self, group: GroupId, color: GroupColor) {
        if let Some(g) = self.get_mut(group) {
            g.color = color;
        }
    }

    /// 解散组（标签留着，变回普通标签）
    pub fn dissolve(&mut self, group: GroupId) -> Vec<TabId> {
        match self.groups.iter().position(|g| g.id == group) {
            Some(index) => self.groups.remove(index).tabs,
            None => Vec::new(),
        }
    }

    /// 关组：返回要关掉的标签（组本身也删掉）
    pub fn close(&mut self, group: GroupId) -> Vec<TabId> {
        self.dissolve(group)
    }

    /// 清理已不存在的标签；只剩 1 个的组自动解散
    pub fn retain(&mut self, alive: &[TabId]) {
        for group in &mut self.groups {
            group.tabs.retain(|tab| alive.contains(tab));
        }
        self.auto_dissolve();
    }

    fn auto_dissolve(&mut self) {
        self.groups.retain(|g| !g.tabs.is_empty());
        // 组解散后，`next_id` 不回退（避免 id 复用导致刚存的会话指向另一个组）
    }

    /// 标签条应该长什么样。`order` = 标签的真实一维顺序。
    pub fn strip(&self, order: &[TabId]) -> Vec<StripEntry> {
        let mut out: Vec<StripEntry> = Vec::new();
        let mut emitted: Vec<GroupId> = Vec::new();

        for tab in order {
            match self.group_of(*tab) {
                None => out.push(StripEntry::Tab(*tab)),
                Some(group_id) => {
                    let Some(group) = self.get(group_id) else {
                        out.push(StripEntry::Tab(*tab));
                        continue;
                    };
                    if !emitted.contains(&group_id) {
                        emitted.push(group_id);
                        let member_tabs: Vec<TabId> = order
                            .iter()
                            .copied()
                            .filter(|t| group.tabs.contains(t))
                            .collect();
                        out.push(StripEntry::Group {
                            id: group.id,
                            color: group.color,
                            name: group.display_name(),
                            collapsed: group.collapsed,
                            tabs: member_tabs,
                        });
                    }
                    if !group.collapsed {
                        out.push(StripEntry::Tab(*tab));
                    }
                }
            }
        }
        out
    }

    /// 折叠组里的成员（UI 用来判断"这个标签当前是否可见/可聚焦"）
    pub fn is_hidden(&self, tab: TabId) -> bool {
        match self.group_of(tab) {
            Some(id) => self.get(id).map(|g| g.collapsed).unwrap_or(false),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups_with(tabs: &[TabId]) -> Groups {
        let mut groups = Groups::new();
        groups.create(tabs, None).unwrap();
        groups
    }

    #[test]
    fn create_skips_tabs_already_grouped() {
        let mut groups = groups_with(&[1, 2]);
        assert!(groups.create(&[2, 3], None).is_some());
        assert_eq!(groups.len(), 2);
        assert_eq!(groups.group_of(3).is_some(), true);
        assert_eq!(groups.group_of(1), Some(1));
        assert_eq!(groups.group_of(2), Some(1));
    }

    #[test]
    fn create_needs_at_least_one_free_tab() {
        let mut groups = groups_with(&[1, 2]);
        assert_eq!(groups.create(&[1], None), None);
    }

    #[test]
    fn single_tab_group_survives_but_empty_group_goes() {
        let mut groups = groups_with(&[1, 2]);
        groups.remove_tab(1);
        assert_eq!(groups.get(1).unwrap().tabs, vec![2], "一个标签的组要留着");
        groups.remove_tab(2);
        assert!(groups.is_empty(), "空组应该删掉");
    }

    #[test]
    fn can_create_group_from_single_tab() {
        let mut groups = Groups::new();
        let id = groups.create(&[7], None).unwrap();
        assert_eq!(groups.get(id).unwrap().tabs, vec![7]);
        let strip = groups.strip(&[7, 8]);
        assert!(matches!(strip[0], StripEntry::Group { .. }));
        assert_eq!(strip[1], StripEntry::Tab(7));
        assert_eq!(strip[2], StripEntry::Tab(8));
    }

    #[test]
    fn strip_expanded_shows_header_then_tabs() {
        let groups = groups_with(&[2, 3]);
        let strip = groups.strip(&[1, 2, 3, 4]);
        // Tab(1) / 组头 / Tab(2) / Tab(3) / Tab(4)
        assert_eq!(strip.len(), 5);
        assert!(matches!(strip[1], StripEntry::Group { id: 1, .. }));
        assert_eq!(strip[2], StripEntry::Tab(2));
        assert_eq!(strip[3], StripEntry::Tab(3));
        assert_eq!(strip[4], StripEntry::Tab(4));
    }

    #[test]
    fn strip_collapsed_hides_members() {
        let mut groups = groups_with(&[2, 3]);
        groups.toggle_collapsed(1);
        let strip = groups.strip(&[1, 2, 3, 4]);
        assert_eq!(strip, vec![
            StripEntry::Tab(1),
            StripEntry::Group {
                id: 1,
                color: GroupColor::Blue,
                name: "组 1".into(),
                collapsed: true,
                tabs: vec![2, 3],
            },
            StripEntry::Tab(4),
        ]);
    }

    #[test]
    fn strip_puts_group_at_first_member_position() {
        let groups = groups_with(&[3, 1]);
        let strip = groups.strip(&[1, 2, 3]);
        // 组头出现在"最早出现的成员"（1）的位置之前：Group / Tab(1) / Tab(2) / Tab(3)
        assert!(matches!(strip[0], StripEntry::Group { .. }));
        assert_eq!(strip[1], StripEntry::Tab(1));
        assert_eq!(strip[2], StripEntry::Tab(2));
        assert_eq!(strip[3], StripEntry::Tab(3));
    }

    #[test]
    fn hidden_members_are_reported() {
        let mut groups = groups_with(&[1, 2]);
        assert!(!groups.is_hidden(1));
        groups.toggle_collapsed(1);
        assert!(groups.is_hidden(1));
        assert!(!groups.is_hidden(9));
    }

    #[test]
    fn retain_drops_dead_tabs_and_empty_groups() {
        let mut groups = groups_with(&[1, 2, 3]);
        groups.retain(&[1, 2]);
        assert_eq!(groups.get(1).unwrap().tabs, vec![1, 2]);
        groups.retain(&[]);
        assert!(groups.is_empty());
    }

    #[test]
    fn names_and_colors() {
        let mut groups = groups_with(&[1, 2]);
        assert_eq!(groups.get(1).unwrap().display_name(), "组 1");
        groups.set_name(1, Some("  工作  "));
        assert_eq!(groups.get(1).unwrap().display_name(), "工作");
        groups.set_name(1, Some("   "));
        assert_eq!(groups.get(1).unwrap().display_name(), "组 1");
        groups.set_color(1, GroupColor::Pink);
        assert_eq!(groups.get(1).unwrap().color, GroupColor::Pink);
    }

    #[test]
    fn dissolve_keeps_tabs_close_returns_them() {
        let mut groups = groups_with(&[1, 2]);
        assert_eq!(groups.dissolve(1), vec![1, 2]);
        assert!(groups.is_empty());
        let mut groups = groups_with(&[3, 4]);
        assert_eq!(groups.close(1), vec![3, 4]);
        assert!(groups.get(1).is_none());
    }

    #[test]
    fn serde_roundtrip() {
        let mut groups = groups_with(&[1, 2]);
        groups.set_name(1, Some("组"));
        let json = serde_json::to_string(&groups).unwrap();
        let back: Groups = serde_json::from_str(&json).unwrap();
        assert_eq!(groups, back);
        assert_eq!(back.group_of(1), Some(1));
    }
}
