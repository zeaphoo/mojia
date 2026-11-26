//! IBus D-Bus interface implementation.

pub mod engine;
pub mod factory;
pub mod service;
pub mod wire;

pub use engine::YunshuEngine;
pub use factory::YunshuFactory;
pub use service::ServiceIface;

/// Interfaces exported by one engine object.
pub const ENGINE_INTERFACES: &[&str] = &[
    "org.freedesktop.IBus.Engine",
    "org.freedesktop.IBus.Service",
];

/// Interfaces exported by the component factory.
pub const FACTORY_INTERFACES: &[&str] = &[
    "org.freedesktop.IBus.Factory",
    "org.freedesktop.IBus.Service",
];

use anyhow::{Context, Result};
use zbus::Connection;

/// Register the component with the running ibus-daemon.
///
/// Normally ibus-daemon discovers components by scanning
/// `/usr/share/ibus/component`, which needs root. A running engine can also
/// announce itself, which is what ibus engines do when started manually.
/// The registration lives until ibus-daemon restarts.
pub async fn register_component(connection: &Connection, exec: &str) -> Result<()> {
    let engine = wire::engine_desc(&wire::EngineDesc {
        name: "yunshu",
        longname: "云书拼音",
        description: "Yunshu Pinyin",
        language: "zh_CN",
        license: "MIT OR Apache-2.0",
        author: "yunshu developers",
        icon: "",
        layout: "us",
        rank: 1,
        symbol: "书",
        textdomain: "yunshu",
    });
    let component = wire::component(
        &wire::ComponentDesc {
            name: crate::BUS_NAME,
            description: "Yunshu Input Method",
            version: crate::VERSION,
            license: "MIT OR Apache-2.0",
            author: "yunshu developers",
            homepage: "https://github.com/zeaphoo/yunshu_ime",
            exec,
            textdomain: "yunshu",
        },
        vec![engine],
    );

    connection
        .call_method(
            Some("org.freedesktop.IBus"),
            "/org/freedesktop/IBus",
            Some("org.freedesktop.IBus"),
            "RegisterComponent",
            &(component,),
        )
        .await
        .context("calling org.freedesktop.IBus.RegisterComponent")?;
    Ok(())
}
