//! `zwlr_output_manager_v1`（wlr-output-management）：**能真的改分辨率的写接口**。
//!
//! ## 为什么要它
//!
//! 在这之前，`display` 设置页只能说"读一下 sysfs"，因为它没有任何写通道：
//! 分辨率/刷新率/旋转/缩放全是只读。这个协议就是 wlroots 生态里改这些的
//! 标准通道 —— `wlr-randr`、`wdisplays`、`kanshi`、`nwg-displays` 都用它，
//! 我们自己的设置中心之后也走同一条路（见 docs/22 §74）。
//!
//! ## 四个接口
//!
//! | 接口 | 干什么 |
//! |---|---|
//! | `zwlr_output_manager_v1` | 绑定后把"现在有哪些头、各自什么状态"发一遍，末尾 `done(serial)` |
//! | `zwlr_output_head_v1` | 一个输出的全部状态：名字、物理尺寸、模式列表、当前位置/变换/缩放 |
//! | `zwlr_output_mode_v1` | 一个可用的像素格式+刷新率组合 |
//! | `zwlr_output_configuration_v1` | 客户端提交的一批修改；`test` 只校验，`apply` 才落地 |
//!
//! ## 三条实现约定（都是踩过的坑）
//!
//! 1. **`serial` 单调递增**。客户端拿 `create_configuration(serial)` 里的 serial
//!    和最新的一比，就知道自己是不是在看过期状态。我们不递增 → `wdisplays`
//!    会拿过期画面去覆盖用户刚做的修改，表现为"改完立刻弹回去"。
//! 2. **`test` 不能改任何东西**。它只解析 + 校验（模式存不存在、会不会把所有
//!    输出都关掉），然后回 `succeeded`/`failed`。真正落地只在 `apply` 里做。
//! 3. **不允许关掉最后一个输出**。只有一个物理屏时，`wlr-randr --output X --off`
//!    会让屏幕全黑，而且**再也没法用键盘把它打开**（敲命令的客户端就在那块
//!    黑屏上）。这里直接回 `failed` 并说明原因，而不是让用户黑屏重启。
//!
//! ## 状态要"重新广播"
//!
//! `apply` 之后、热插拔之后，已经绑定的 manager 必须收到新状态 + 新 `serial`，
//! 否则 `wdisplays` 界面上显示的还是旧分辨率（用户会以为没生效）。
//! 统一走 [`sync_managers`]：和 `space` 对账（补新头、收旧头），再逐个重发
//! 可变状态，最后 `done(serial)`。

// wayland-server 要求 user data 是 `Send + Sync`（它内部包了 Arc）。
// 我们其实是单线程的，所以用锁包一层只为满足 trait 约束，不存在竞争。
use std::sync::{Arc, Mutex};

use smithay::{
    output::{Mode, Output},
    reexports::{
        wayland_protocols_wlr::output_management::v1::server::{
            zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
            zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
            zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
            zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
            zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
        },
        wayland_server::{
            protocol::wl_output,
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::Transform,
};
use tracing::{debug, info, warn};

use crate::{backend::OutputChange, state::Mojia};

/// 我们实现的协议版本（XML 里最新是 4：多了 `serial_number` / `adaptive_sync`）
const VERSION: u32 = 4;

// ---------------------------------------------------------------- 状态

#[derive(Default)]
pub struct OutputManagementState {
    /// 单调递增；每次状态变化 +1
    pub serial: u32,
    pub managers: Vec<ManagerBinding>,
}

/// 一个绑定上来的 manager 客户端，以及**我们发给它的那些对象**。
///
/// 必须记下来：`apply` 之后要往同一批对象上重发状态（客户端拿对象 id 认人），
/// 热插拔时要给它们补头/收头。
pub struct ManagerBinding {
    pub manager: ZwlrOutputManagerV1,
    pub heads: Vec<HeadBinding>,
}

pub struct HeadBinding {
    /// 用 `Output` 对账（拔掉显示器时 space 里就没它了）
    pub output: Output,
    pub head: ZwlrOutputHeadV1,
    /// 已发出的模式对象：`current_mode` 事件必须复用**同一个**对象
    pub modes: Vec<(Mode, ZwlrOutputModeV1)>,
}

/// 一次 `create_configuration`：客户端提交的整批修改。
///
/// 配置头对象（`zwlr_output_configuration_head_v1`）只往里面写**自己的那一格**，
/// 所以用 `Rc<RefCell<>>` 共享 —— 上层的 `apply` 才看得到所有格。
pub struct ConfigurationData {
    /// 已经被 `apply`/`test` 消费掉了（协议规定之后的请求必须忽略）
    pub consumed: bool,
    pub heads: Vec<ConfigHead>,
}

pub struct ConfigHead {
    pub output: Output,
    pub mode: Option<Mode>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

/// 配置对象的 user data
pub struct ConfigShared(pub Arc<Mutex<ConfigurationData>>);

impl ConfigShared {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(ConfigurationData {
            consumed: false,
            heads: Vec::new(),
        })))
    }
}

/// 配置头对象的 user data：(共享配置, 第几格)
pub struct ConfigHeadRef {
    pub config: Arc<Mutex<ConfigurationData>>,
    pub index: usize,
}

// ---------------------------------------------------------------- 初始化

pub fn init(display: &DisplayHandle) {
    display.create_global::<Mojia, ZwlrOutputManagerV1, ()>(VERSION, ());
    tracing::info!("已启用：wlr-output-management（wlr-randr / wdisplays 能改分辨率）");
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for Mojia {
    fn bind(
        state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrOutputManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        state.output_management.managers.push(ManagerBinding {
            manager,
            heads: Vec::new(),
        });
        // 绑定就是为了拿当前状态：立刻发一遍
        sync_managers(state);
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Mojia {
    fn request(
        state: &mut Self,
        _client: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                if serial != state.output_management.serial {
                    // 客户端在看过期状态。协议规定这时必须拒绝：否则它会拿旧值
                    // 覆盖掉别人（比如设置中心）刚改好的东西。
                    warn!(
                        client_serial = serial,
                        current = state.output_management.serial,
                        "output-management：客户端 serial 过期，拒绝这份配置"
                    );
                    let config = data_init.init(
                        id,
                        ConfigShared(Arc::new(Mutex::new(ConfigurationData {
                            consumed: true,
                            heads: Vec::new(),
                        }))),
                    );
                    config.cancelled();
                    return;
                }
                data_init.init(id, ConfigShared::new());
                debug!(serial, "output-management：客户端新建配置");
            }
            zwlr_output_manager_v1::Request::Stop => {
                state
                    .output_management
                    .managers
                    .retain(|binding| binding.manager != *manager);
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: smithay::reexports::wayland_server::backend::ClientId,
        manager: &ZwlrOutputManagerV1,
        _data: &(),
    ) {
        // manager 对象没了（客户端退出）→ 连它的头一起丢掉
        state
            .output_management
            .managers
            .retain(|binding| binding.manager != *manager);
    }
}

// 头/模式对象：客户端 release 之后什么都不用做（资源由协议层回收），
// 但 `create_resource` 要求有 `Dispatch` 实现。
impl Dispatch<ZwlrOutputHeadV1, ()> for Mojia {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _head: &ZwlrOutputHeadV1,
        _request: zwlr_output_head_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwlrOutputModeV1, ()> for Mojia {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _mode: &ZwlrOutputModeV1,
        _request: zwlr_output_mode_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

// ---------------------------------------------------------------- 配置

impl Dispatch<ZwlrOutputConfigurationV1, ConfigShared> for Mojia {
    fn request(
        state: &mut Self,
        _client: &Client,
        config: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &ConfigShared,
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        // 协议规定：apply/test 之后这个对象上的请求一律忽略
        if data.0.lock().map(|guard| guard.consumed).unwrap_or(true) {
            return;
        }
        match request {
            zwlr_output_configuration_v1::Request::EnableHead { id, head } => {
                let Some(output) = state.output_of_head(&head) else {
                    warn!("output-management：enable_head 给了个不认识的头");
                    return;
                };
                let index = {
                    let mut guard = data.0.lock().expect("配置锁");
                    // 协议：一个头在一次配置里只能出现一次
                    if guard.heads.iter().any(|item| item.output == output) {
                        warn!("output-management：同一个头被配置了两次，忽略");
                        return;
                    }
                    guard.heads.push(ConfigHead {
                        output,
                        mode: None,
                        position: None,
                        transform: None,
                        scale: None,
                    });
                    guard.heads.len() - 1
                };
                data_init.init(
                    id,
                    ConfigHeadRef {
                        config: data.0.clone(),
                        index,
                    },
                );
            }
            zwlr_output_configuration_v1::Request::DisableHead { head } => {
                let Some(output) = state.output_of_head(&head) else { return };
                // 记成 `mode: None` 表示"关掉"（见 `peek_changes`）
                data.0.lock().expect("配置锁").heads.push(ConfigHead {
                    output,
                    mode: None,
                    position: None,
                    transform: None,
                    scale: None,
                });
            }
            zwlr_output_configuration_v1::Request::Apply => {
                let changes = take_changes(&data.0);
                match state.apply_output_changes(&changes) {
                    Ok(()) => {
                        config.succeeded();
                        // 落地后必须广播新状态 + 新 serial
                        sync_managers(state);
                        info!(changes = changes.len(), "output-management：配置已应用");
                    }
                    Err(err) => {
                        warn!(%err, "output-management：应用配置失败");
                        config.failed();
                    }
                }
            }
            zwlr_output_configuration_v1::Request::Test => {
                // 只校验，不落地（`test` 之后协议允许继续改，所以不动 consumed）
                let changes = {
                    let guard = data.0.lock().expect("配置锁");
                    peek_changes(&guard)
                };
                match state.validate_output_changes(&changes) {
                    Ok(()) => config.succeeded(),
                    Err(err) => {
                        debug!(%err, "output-management：test 不通过");
                        config.failed();
                    }
                }
            }
            zwlr_output_configuration_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, ConfigHeadRef> for Mojia {
    fn request(
        state: &mut Self,
        _client: &Client,
        _head: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        data: &ConfigHeadRef,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let mut guard = data.config.lock().expect("配置锁");
        if guard.consumed {
            return;
        }
        let Some(entry) = guard.heads.get_mut(data.index) else { return };
        match request {
            zwlr_output_configuration_head_v1::Request::SetMode { mode } => {
                match state.mode_of_resource(&mode) {
                    Some(value) => entry.mode = Some(value),
                    None => warn!("output-management：set_mode 给了个不属于任何头的模式"),
                }
            }
            zwlr_output_configuration_head_v1::Request::SetCustomMode { width, height, refresh } => {
                if width <= 0 || height <= 0 {
                    warn!("output-management：自定义模式尺寸非法，忽略");
                    return;
                }
                entry.mode = Some(Mode {
                    size: (width, height).into(),
                    refresh,
                });
            }
            zwlr_output_configuration_head_v1::Request::SetPosition { x, y } => {
                entry.position = Some((x, y));
            }
            zwlr_output_configuration_head_v1::Request::SetTransform { transform } => {
                entry.transform = Some(transform_from_wl(transform));
            }
            zwlr_output_configuration_head_v1::Request::SetScale { scale } => {
                entry.scale = Some(scale);
            }
            zwlr_output_configuration_head_v1::Request::SetAdaptiveSync { .. } => {
                // 我们的 DRM 后端没接 VRR。head 上发的是 `Disabled`，客户端看到的
                // 始终是真状态；这里明确忽略，而不是假装记下了。
            }
            _ => {}
        }
    }
}

/// 把整批配置算成后端能执行的改动，并标记成已消费。
fn take_changes(config: &Arc<Mutex<ConfigurationData>>) -> Vec<OutputChange> {
    let mut guard = config.lock().expect("配置锁");
    guard.consumed = true;
    peek_changes(&guard)
}

fn peek_changes(config: &ConfigurationData) -> Vec<OutputChange> {
    config
        .heads
        .iter()
        .map(|head| {
            // `enable_head` 之后没设 mode = 用当前模式；`disable_head` 记的是
            // 一条 `mode: None` 且没有再 enable 过的记录。
            let enabled = head.mode.is_some()
                || head.position.is_some()
                || head.transform.is_some()
                || head.scale.is_some();
            OutputChange {
                output_name: head.output.name(),
                enabled,
                mode: head.mode,
                position: head.position,
                transform: head.transform,
                scale: head.scale,
            }
        })
        .collect()
}

// ---------------------------------------------------------------- 广播

/// 和 `space` 对账：补新头、收旧头、逐个重发可变状态，最后 `done(serial)`。
///
/// 三个地方都调它：`bind`（初始化）、`apply` 之后、DRM 热插拔之后。
pub fn sync_managers(state: &mut Mojia) {
    if state.output_management.managers.is_empty() {
        return;
    }
    state.output_management.serial = state.output_management.serial.wrapping_add(1);
    let serial = state.output_management.serial;
    let backend = state.backend.clone();
    let backend = backend.as_deref();
    let outputs: Vec<Output> = state.space.outputs().cloned().collect();

    // 先把要新建的头算出来（建对象要 &DisplayHandle，借 state 会冲突）
    let mut plans: Vec<(usize, Vec<Output>)> = Vec::new();
    for (index, binding) in state.output_management.managers.iter_mut().enumerate() {
        // 1) 收掉 space 里已经没有的、以及客户端已经 release 掉的头
        let mut removed = Vec::new();
        binding.heads.retain(|item| {
            let keep = outputs.contains(&item.output) && item.head.is_alive();
            if !keep && item.head.is_alive() {
                removed.push(item.head.clone());
            }
            keep
        });
        for head in removed {
            head.finished();
            if let Some(client) = head.client() {
                let _ = client;
            }
        }
        // 2) 记下还缺哪些头
        let missing: Vec<Output> = outputs
            .iter()
            .filter(|output| !binding.heads.iter().any(|item| &item.output == *output))
            .cloned()
            .collect();
        if !missing.is_empty() {
            plans.push((index, missing));
        }
    }

    for (index, missing) in plans {
        for output in missing {
            let dh = state.display_handle.clone();
            let Some(binding) = state.output_management.managers.get(index) else { continue };
            let manager = binding.manager.clone();
            let head = send_new_head(&dh, &manager, &output, backend);
            if let Some(binding) = state.output_management.managers.get_mut(index) {
                binding.heads.push(head);
            }
        }
    }

    // 3) 重发可变状态（位置/变换/缩放/当前模式可能都变了）
    // 只借 `state.backend` 的不可变引用，不和 `managers` 的借用打架
    let backend = state.backend.as_deref();
    for binding in &state.output_management.managers {
        for item in &binding.heads {
            send_mutable_head_state(item, backend);
        }
        binding.manager.done(serial);
    }
    debug!(
        serial,
        managers = state.output_management.managers.len(),
        "output-management：已广播状态"
    );
}

/// 新建一个头对象 + 它的模式列表 + 初始状态。
fn send_new_head(
    dh: &DisplayHandle,
    manager: &ZwlrOutputManagerV1,
    output: &Output,
    backend: Option<&dyn crate::backend::BackendHandle>,
) -> HeadBinding {
    let client = manager.client().expect("manager 没有 client？");
    let head = client
        .create_resource::<ZwlrOutputHeadV1, _, Mojia>(dh, 1, ())
        .expect("创建 zwlr_output_head_v1 失败");
    manager.head(&head);

    head.name(short_name(output));
    head.description(output.description());
    let physical = output.physical_properties();
    head.physical_size(physical.size.w, physical.size.h);
    head.make(physical.make);
    head.model(physical.model);
    head.serial_number(String::new());

    let mut modes = Vec::new();
    let preferred = output.preferred_mode();
    for mode in output.modes() {
        let Ok(mode_obj) = client.create_resource::<ZwlrOutputModeV1, _, Mojia>(dh, 1, ()) else {
            break;
        };
        head.mode(&mode_obj);
        mode_obj.size(mode.size.w, mode.size.h);
        mode_obj.refresh(mode.refresh);
        if preferred == Some(mode) {
            mode_obj.preferred();
        }
        modes.push((mode, mode_obj));
    }
    // v4 必须有这个事件；我们没接 VRR，就如实说 Disabled
    head.adaptive_sync(zwlr_output_head_v1::AdaptiveSyncState::Disabled);

    let binding = HeadBinding {
        output: output.clone(),
        head,
        modes,
    };
    send_mutable_head_state(&binding, backend);
    binding
}

/// 重发"会变的那几个"字段。
fn send_mutable_head_state(
    binding: &HeadBinding,
    backend: Option<&dyn crate::backend::BackendHandle>,
) {
    let output = &binding.output;
    let head = &binding.head;
    head.enabled(1);
    if let Some((_, mode_obj)) = output
        .current_mode()
        .and_then(|mode| binding.modes.iter().find(|(value, _)| *value == mode))
    {
        head.current_mode(mode_obj);
    }
    // 注意：协议里的 position 是**输出逻辑坐标**，和 `space` 里的位置是同一个
    let location = output.current_location();
    head.position(location.x, location.y);
    // `Output` 上挂的是**内部方向**（DRM 带翻转补偿），协议里要给**用户方向**
    let internal = output.current_transform();
    let user = backend.map(|b| b.compensate_transform(internal)).unwrap_or(internal);
    head.transform(transform_to_wl(user));
    head.scale(output.current_scale().fractional_scale());
}

// ---------------------------------------------------------------- 工具

/// 头对象 → 它对应的输出
impl Mojia {
    fn output_of_head(&self, head: &ZwlrOutputHeadV1) -> Option<Output> {
        self.output_management
            .managers
            .iter()
            .flat_map(|binding| binding.heads.iter())
            .find(|item| item.head == *head)
            .map(|item| item.output.clone())
    }

    /// 模式对象 → 它对应的 `Mode`
    fn mode_of_resource(&self, mode: &ZwlrOutputModeV1) -> Option<Mode> {
        self.output_management
            .managers
            .iter()
            .flat_map(|binding| binding.heads.iter())
            .flat_map(|head| head.modes.iter())
            .find(|(_, obj)| obj == mode)
            .map(|(value, _)| *value)
    }
}

fn transform_from_wl(transform: smithay::reexports::wayland_server::WEnum<wl_output::Transform>) -> Transform {
    let Ok(transform) = transform.into_result() else {
        warn!("output-management：不认识 transform 取值，按 Normal 处理");
        return Transform::Normal;
    };
    match transform {
        wl_output::Transform::_90 => Transform::_90,
        wl_output::Transform::_180 => Transform::_180,
        wl_output::Transform::_270 => Transform::_270,
        wl_output::Transform::Flipped => Transform::Flipped,
        wl_output::Transform::Flipped90 => Transform::Flipped90,
        wl_output::Transform::Flipped180 => Transform::Flipped180,
        wl_output::Transform::Flipped270 => Transform::Flipped270,
        _ => Transform::Normal,
    }
}

fn transform_to_wl(transform: Transform) -> wl_output::Transform {
    match transform {
        Transform::_90 => wl_output::Transform::_90,
        Transform::_180 => wl_output::Transform::_180,
        Transform::_270 => wl_output::Transform::_270,
        Transform::Flipped => wl_output::Transform::Flipped,
        Transform::Flipped90 => wl_output::Transform::Flipped90,
        Transform::Flipped180 => wl_output::Transform::Flipped180,
        Transform::Flipped270 => wl_output::Transform::Flipped270,
        Transform::Normal => wl_output::Transform::Normal,
    }
}

/// `mojia-drm-HDMI-A-1` → `HDMI-A-1`（协议里 name 一般就是连接器名）
fn short_name(output: &Output) -> String {
    let name = output.name();
    match name.strip_prefix("mojia-drm-") {
        Some(rest) => rest.to_string(),
        None => name,
    }
}
