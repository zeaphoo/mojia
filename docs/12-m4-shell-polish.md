# M4（四）· Shell 完善：通知中心、Dock 菜单、空闲自动锁

> 这一轮不加新协议，把 Shell 侧"缺了就难用"的三块补齐，并顺手修掉了两个
> 在补它们的过程中才暴露出来的 bug。

## 1. 通知中心（历史 + 勿扰）

![通知中心](images/m4-notification-center.png)

之前只有"右上角气泡，5 秒消失"——错过了就没了。现在：

| 能力 | 实现 |
|---|---|
| 历史 | `NotificationStore`（`Rc<RefCell<Vec<StoredNotification>>>`，上限 100 条，超了丢最旧） |
| 面板入口 | 铃铛按钮 + 未读角标（`9+` 封顶），打开 popover 即视为"已读" |
| 列表项 | 应用名 · 相对时间（刚刚 / N 分钟前 / 时:分）· 摘要 · 正文 · 单条移除 |
| 清空 | 头部垃圾桶按钮 |
| **勿扰** | 头部开关：只记历史、不弹气泡（`AtomicBool`，D-Bus 线程只读它） |

数据流：D-Bus 线程（zbus/tokio）→ `async_channel` → GTK 主线程 → `push()` →
先写历史、再看勿扰决定要不要弹气泡。**历史与气泡共用同一份 store**，
所以面板里的列表和看到的泡泡永远一致。

## 2. Dock 右键菜单

![Dock 菜单](images/m4-dock-menu.png)

| 菜单项 | 行为 |
|---|---|
| 每个窗口一行 | 点击切换；行尾 × 关闭该窗口 |
| 新建窗口 | 启动对应 `.desktop`（拿不到 `.desktop` 时这项不显示） |
| 固定到 Dock / 从 Dock 移除 | 改 `~/.config/mojia/dock.conf` 并立刻重建 Dock |

写回 `dock.conf` 时保留一行说明注释，格式和手写的一样（一行一个 `.desktop` 文件名）。

## 3. 空闲自动锁

```
gsettings org.gnome.desktop.session idle-delay（秒）
        ↓ Shell 启动时读 + connect_changed 监听
{"request":"set_idle_timeout","seconds":900}
        ↓ 控制面
合成器 Mojia.idle_timeout + 1 秒心跳检查 last_activity
        ↓ 超时
set_locked(true)（和 Mod+L 走同一条路径）
```

- **配置的唯一真相仍在 gsettings**（DR-4）：用户在「设置 → 电源 → 空白屏幕」
  里改，行为立刻生效，不用重启会话。
- 改配置是在 Shell 侧做（合成器不链 GIO），低频配置走控制面 JSON 正合适。
- 锁屏**期间**不重复锁，并且把计时基准往前推 —— 否则输密码输到一半会"闪"一下。
- 心跳线程每秒醒一次（`calloop::channel` + 线程）。为什么不用 calloop 的 `Timer`：
  0.13 的 `Timer` 触发一次就把 deadline 清了，要周期触发只能每次重新插入
  （注册只增不减），或者在回调里拿到 `&mut Timer`（拿不到）。

实测：把超时设成 5 秒 → 最后一次输入后 5~6 秒锁定；期间有输入则不锁。

## 4. 这轮踩的两个坑（都很隐蔽）

### 4.1 `focus_window` 每次点击都 publish → Shell 重建 → 正在按的控件被销毁

现象：Dock 的右键菜单**永远弹不出来**（左键点击却正常）。
排查：给 Dock 窗口挂了个"能看到所有按键"的探针 —— 右键能收到；
但给每个图标容器挂的右键手势收不到。

根因：点击组件会走 `focus_window(Some(组件窗口))`，而 `focus_window` 结尾无条件
`publish_state()`。Shell 收到快照后**重建 Dock 的所有图标按钮**，
按下手势所在的那个 widget 当场被销毁，手势序列随之中断。

修法两条（都要）：
1. `focus_window` 只在**焦点真的变了**时 publish（原来连"焦点还是那么些窗口"也发）
2. `Dock::update` 在快照没变时直接返回（`Snapshot: PartialEq`）

顺带收益：鼠标点击不再每次都重建一遍面板/Dock 的控件，少了一堆无谓的
allocation、也少了一类"控件在指针底下突然消失"的怪现象。

### 4.2 右键手势要挂在**外层容器**上

`GtkButton` 自己的点击手势会在同一阶段先认领事件，挂在 `GtkButton` 上的
`GestureClick(button=3)` 收不到。现在每个 Dock 图标外面包一层透明 `GtkBox`，
手势挂在 Box 上（再加上"捕获阶段"双保险）。

这已经是第三次栽在 GTK 的事件相位上了（概览的 Esc、锁屏按键日志、Dock 右键）。
经验：**凡是"事件像是没到"的地方，先怀疑相位（Capture/Bubble）和被谁消费了。**

## 5. 还没做的（Shell 侧）

| 项 | 说明 |
|---|---|
| Dock 悬停缩略图 | 要 `ext-image-copy-capture`（合成器把窗口渲染成 dmabuf 给 Shell） |
| Dock 自动隐藏 / 拖拽重排 | 纯 Shell 逻辑，可独立做 |
| 桌面图标 | 壁纸层（`background` 角色组件）+ 文件监视 |
| 剪贴板历史 | 要 `ext-data-control-v1` |
| OSD（音量/亮度） | 需要真机（PipeWire/`/sys/class/backlight`） |
| 输入法指示 | 要 `text-input-v3` + `input-method-v2` |
| 多屏锁屏 | 每个输出一个 `lock:<output>` 组件（nested 只有单屏，无法验证） |
| 快速设置菜单 | 音量/亮度/Wi-Fi/蓝牙开关，多数要真机或额外 D-Bus 服务 |
