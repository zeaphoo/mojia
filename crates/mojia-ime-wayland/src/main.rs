//! `mojia-ime-wayland`：给原生 Wayland 合成器的输入法前端。
//!
//! IBus 前端（`mojia-ime-engine`）服务于 GNOME/KDE；这个前端服务于实现了
//! `zwp_text_input_v3` + `zwp_input_method_v2` 的合成器（MOJIA、以及任何
//! 走同一套协议的合成器）。两边共用 `mojia-ime-session` 的按键语义。
//!
//! ```text
//! 输入法进程（本程序）
//!    ├── zwp_input_method_v2        ← 激活/停用、内容类型、附近文本
//!    ├── zwp_input_method_keyboard_grab_v2 ← 一个不落的所有按键
//!    └── zwp_input_popup_surface_v2 ← 候选窗（合成器负责摆位置）
//! ```

mod app;
mod popup;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use clap::Parser;
use mojia_ime_config::{paths, Config};
use mojia_ime_session::dict;
use mojia_ime_session::Session;

#[derive(Parser, Debug)]
#[command(name = "mojia-ime-wayland", about = "Mojia input method for Wayland compositors")]
struct Args {
    /// Override the data directory that holds the compiled dictionary.
    #[arg(long, env = "MOJIA_IME_DATA_DIR")]
    data_dir: Option<PathBuf>,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .without_time()
        .init();

    let args = Args::parse();
    paths::migrate_legacy_layout();

    let config = Config::load();
    let data_dir = args.data_dir.unwrap_or_else(dict::data_dir);
    let dictionaries = dict::load_set(&data_dir, &config);
    if dictionaries.is_none() {
        tracing::warn!(
            data_dir = %data_dir.display(),
            "没有找到已编译的词典，先运行 `mojia-ime-cli deploy --mini`"
        );
    }

    let config = Arc::new(Mutex::new(config));
    let userdb_dir = paths::userdb_dir();
    let primary = dictionaries.as_ref().and_then(|set| set.primary());
    let user_dict = if config.lock().unwrap().user_dict.enabled {
        dict::load_user_dict(primary.as_deref(), &userdb_dir).map(|dict| {
            dict::spawn_user_dict_flusher(Arc::clone(&dict));
            dict
        })
    } else {
        None
    };
    let grammar = dict::load_personal_grammar(&data_dir);
    dict::spawn_personal_grammar_flusher(Arc::clone(&grammar));

    let session = Session::new(dictionaries, user_dict, Some(grammar), config);
    let conn = wayland_client::Connection::connect_to_env()?;
    let (app, queue) = app::App::new(session, &conn)?;
    tracing::info!(socket = ?conn.display(), "mojia-ime-wayland 已就绪");
    app.run(queue)
}
