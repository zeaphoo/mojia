//! 工作区模式：**读 gsettings，下发给合成器**。
//!
//! 真源是两个 GNOME 键（和 GNOME 46 完全一致，用户换到 GNOME 也不会丢设置）：
//! * `org.gnome.mutter dynamic-workspaces`（b）：动态工作区开关
//! * `org.gnome.desktop.wm.preferences num-workspaces`（i）：固定模式下用几个
//!
//! 合成器自己**不读 dconf**（它是纯 Wayland 进程），Shell 把两个值合成一条
//! `Request::SetWorkspaces` 发过去。缺 schema 时什么都不发：合成器保持它默认的
//! 动态行为，比猜一个数字好。

use std::time::Duration;

use gtk::prelude::*;
use tracing::{info, warn};

use crate::client::{Client, Request};

const SCHEMA_MUTTER: &str = "org.gnome.mutter";
const KEY_DYNAMIC: &str = "dynamic-workspaces";
const SCHEMA_WM: &str = "org.gnome.desktop.wm.preferences";
const KEY_COUNT: &str = "num-workspaces";

/// 开始跟踪工作区设置。必须在 GTK 主线程调用。
pub fn watch(client: Client) {
    let Some(dynamic_schema) = lookup(SCHEMA_MUTTER) else {
        warn!("找不到 {SCHEMA_MUTTER}，工作区模式保持合成器默认");
        return;
    };
    let Some(count_schema) = lookup(SCHEMA_WM) else {
        warn!("找不到 {SCHEMA_WM}，工作区模式保持合成器默认");
        return;
    };

    let dynamic = gio::Settings::new_full(&dynamic_schema, None::<&gio::SettingsBackend>, None);
    let count = gio::Settings::new_full(&count_schema, None::<&gio::SettingsBackend>, None);

    let push = {
        let client = client.clone();
        let dynamic = dynamic.clone();
        let count = count.clone();
        move || {
            let dynamic_on = dynamic.boolean(KEY_DYNAMIC);
            let fixed = count.int(KEY_COUNT).clamp(2, 12) as usize;
            info!(dynamic_on, fixed, "下发工作区模式");
            client.request(&Request::SetWorkspaces { dynamic: dynamic_on, count: fixed });
        }
    };

    push();

    {
        let push = push.clone();
        dynamic.connect_changed(Some(KEY_DYNAMIC), move |_, _| push());
    }
    {
        let push = push.clone();
        count.connect_changed(Some(KEY_COUNT), move |_, _| push());
    }

    // Settings 要活到进程结束（连接挂在对象上）
    let keep = (dynamic, count);
    glib::timeout_add_local(Duration::from_secs(3600), move || {
        let _ = &keep;
        glib::ControlFlow::Continue
    });
}

fn lookup(schema: &str) -> Option<gio::SettingsSchema> {
    gio::SettingsSchemaSource::default()?.lookup(schema, true)
}
