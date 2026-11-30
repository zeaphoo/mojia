//! ConfigCowRef: copy-on-write references for config tree mutations.
//!
//! Mirrors librime's `rime/config/config_cow_ref.h`

use crate::config::config_data::ConfigData;
use crate::config::config_types::*;

/// A copy-on-write reference for ConfigMap entries.
pub struct ConfigCowMapRef {
    parent: ConfigItemRef,
    key: String,
    copied: bool,
}

impl ConfigCowMapRef {
    pub fn new(parent: ConfigItemRef, key: &str) -> Self {
        ConfigCowMapRef {
            parent,
            key: key.to_string(),
            copied: false,
        }
    }

    pub fn get_item(&self) -> Option<ConfigItem> {
        if let Some(ConfigItem::Map(map)) = self.parent.get_item() {
            map.get(&self.key).cloned()
        } else {
            None
        }
    }

    pub fn set_item(&mut self, item: ConfigItem) {
        if !self.copied {
            // COW: copy the map before modifying
            let mut new_map = match self.parent.get_item() {
                Some(ConfigItem::Map(map)) => map,
                _ => ConfigMap::new(),
            };
            // Deep copy - create a new map with all entries
            let mut copy = ConfigMap::new();
            for (k, v) in &new_map.map {
                copy.set(k, v.clone());
            }
            self.parent.set_item(ConfigItem::Map(copy));
            self.copied = true;
        }

        // Now set the value
        if let Some(ConfigItem::Map(map)) = self.parent.get_item() {
            let mut new_map = map.clone();
            new_map.set(&self.key, item);
            self.parent.set_item(ConfigItem::Map(new_map));
        }
    }
}

/// A copy-on-write reference for ConfigList entries.
pub struct ConfigCowListRef {
    parent: ConfigItemRef,
    key: String,
    copied: bool,
}

impl ConfigCowListRef {
    pub fn new(parent: ConfigItemRef, key: &str) -> Self {
        ConfigCowListRef {
            parent,
            key: key.to_string(),
            copied: false,
        }
    }

    pub fn get_item(&self) -> Option<ConfigItem> {
        if let Some(ConfigItem::List(list)) = self.parent.get_item() {
            let index = ConfigData::resolve_list_index(&list, &self.key, true);
            list.get_at(index).cloned()
        } else {
            None
        }
    }

    pub fn set_item(&mut self, item: ConfigItem) {
        if !self.copied {
            let new_list = match self.parent.get_item() {
                Some(ConfigItem::List(list)) => list.clone(),
                _ => ConfigList::new(),
            };
            self.parent.set_item(ConfigItem::List(new_list));
            self.copied = true;
        }

        if let Some(ConfigItem::List(list)) = self.parent.get_item() {
            let mut new_list = list.clone();
            let index = ConfigData::resolve_list_index(&new_list, &self.key, false);
            new_list.set_at(index, item);
            self.parent.set_item(ConfigItem::List(new_list));
        }
    }
}

/// Create the appropriate COW reference based on whether the key is a list reference.
pub fn cow(parent: ConfigItemRef, key: &str) -> ConfigItemRef {
    if ConfigData::is_list_item_reference(key) {
        // For list item references, use the parent directly with index notation
        if let Some(ConfigItem::List(list)) = parent.get_item() {
            let index = ConfigData::resolve_list_index(&list, key, true);
            parent.index_list(index)
        } else {
            parent.key_map(key)
        }
    } else {
        parent.key_map(key)
    }
}
