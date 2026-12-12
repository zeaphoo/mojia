//! `org.freedesktop.FileManager1`：让浏览器 / `xdg-open` / 其他应用能说
//! "在文件管理器里显示这个文件"。
//!
//! 为什么要它：Chrome/Firefox 的"在文件夹中显示"、终端里的
//! `dbus-send … ShowItems`、以及 GNOME 的"打开所在位置"都走这条总线接口。
//! 不注册的话这些功能会静默失败（或者去拉起 Nautilus）。
//!
//! 实现方式：**独立线程 + 自己的 tokio 运行时**跑 zbus 服务端，请求经
//! `async_channel` 送到 GTK 主循环。这样 core 不需要主循环，UI 也不需要知道 D-Bus。
//!
//! 与仓库其它部分一致：D-Bus 用 `zbus`（`mojia-shell` 也是），不用 GLib 的 D-Bus 封装。

use async_channel::Sender;

/// 一次"显示"请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowRequest {
    /// 要显示的文件或目录（URI）。
    pub uris: Vec<String>,
    /// `true` = 显示并选中这些文件（`ShowItems`）；`false` = 只打开目录（`ShowFolders`）。
    pub select: bool,
}

/// 服务端本体。
struct FileManager1 {
    requests: Sender<ShowRequest>,
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl FileManager1 {
    /// 打开这些文件夹。
    async fn show_folders(&self, uris: Vec<String>, _startup_id: String) {
        let _ = self
            .requests
            .send(ShowRequest {
                uris,
                select: false,
            })
            .await;
    }

    /// 打开文件夹并选中这些条目。
    async fn show_items(&self, uris: Vec<String>, _startup_id: String) {
        let _ = self.requests.send(ShowRequest { uris, select: true }).await;
    }

    /// 显示属性对话框（F6 的属性页做好之后才真正实现）。
    async fn show_item_properties(&self, uris: Vec<String>, _startup_id: String) {
        let _ = self.requests.send(ShowRequest { uris, select: true }).await;
    }
}

/// 在独立线程里注册 `org.freedesktop.FileManager1`。
///
/// 返回 `false` 表示没有会话总线（沙箱/无头环境）：调用方应当降级 ——
/// 只保留命令行参数，不影响文件管理器本身。
pub fn serve(requests: Sender<ShowRequest>) -> bool {
    let (ready_sender, ready_receiver) = std::sync::mpsc::channel::<bool>();
    let spawned = std::thread::Builder::new()
        .name("mojia-files-filemanager1".to_string())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                let _ = ready_sender.send(false);
                return;
            };
            runtime.block_on(async move {
                // `MOJIA_FILES_DBUS_ADDRESS` 让测试/沙箱指定一条独立的会话总线；
                // 不设就走真正的会话总线。
                let builder = match std::env::var("MOJIA_FILES_DBUS_ADDRESS") {
                    Ok(address) => zbus::connection::Builder::address(address.as_str()),
                    Err(_) => zbus::connection::Builder::session(),
                };
                let Ok(builder) = builder else {
                    tracing::info!("没有会话总线，FileManager1 不注册");
                    let _ = ready_sender.send(false);
                    return;
                };
                let builder = builder
                    .name("org.freedesktop.FileManager1")
                    .and_then(|builder| {
                        builder.serve_at("/org/freedesktop/FileManager1", FileManager1 { requests })
                    });
                let Ok(builder) = builder else {
                    tracing::warn!("准备 FileManager1 接口失败");
                    let _ = ready_sender.send(false);
                    return;
                };
                match builder.build().await {
                    Ok(_connection) => {
                        tracing::info!("已注册 org.freedesktop.FileManager1");
                        let _ = ready_sender.send(true);
                        // 连接要一直活着：服务对象由它持有。
                        std::future::pending::<()>().await;
                    }
                    Err(error) => {
                        tracing::warn!("注册 org.freedesktop.FileManager1 失败：{error}");
                        let _ = ready_sender.send(false);
                    }
                }
            });
        });
    if spawned.is_err() {
        return false;
    }
    ready_receiver
        .recv_timeout(std::time::Duration::from_secs(3))
        .unwrap_or(false)
}
