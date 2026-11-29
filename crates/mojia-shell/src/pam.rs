//! PAM 认证（锁屏用）。
//!
//! 只做一件最小的事：`pam_start("login")` → `pam_authenticate` → `pam_acct_mgmt`。
//! 不引入第三方 crate —— PAM 的应用侧 ABI 就那几个函数和一个对话回调，
//! 手写 FFI 反而比拉一个长期没人维护的绑定更可控（也避免引入 `libpam-sys`
//! 那种把整个头文件翻译一遍的依赖）。
//!
//! ## 对话回调（conversation）为什么要自己 malloc
//!
//! PAM 的约定是：模块要密码时把 `pam_message` 交给我们，我们把**堆上分配的**
//! `pam_response` 数组交回去，**由 PAM 负责 free**。所以这里必须用 libc 的
//! `calloc`/`strdup`，不能用 Rust 的 `String`/`Box`（分配器不同，free 会崩）。
//!
//! ## 线程
//!
//! `pam_authenticate` 会读 `/etc/pam.d/*`、跑 pam_unix、可能调辅助程序，
//! 是**阻塞**的。必须在独立线程里跑，结果回抛给 GTK 主线程（见 `lock.rs`）。

use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    ptr,
};

const PAM_SUCCESS: c_int = 0;
/// 密码错/次数超限/拿不到认证信息 —— UI 上都是"密码不对，再试一次"
const PAM_AUTH_ERR: c_int = 6;
const PAM_CRED_INSUFFICIENT: c_int = 7;
const PAM_MAXTRIES: c_int = 11;

const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;

const PAM_CONV_ERR: c_int = 19;
const PAM_BUF_ERR: c_int = 5;

/// `struct pam_message`
#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

/// `struct pam_response`
#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type ConvFn = extern "C" fn(
    num_msg: c_int,
    msg: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int;

/// `struct pam_conv`
#[repr(C)]
struct PamConv {
    conv: Option<ConvFn>,
    appdata_ptr: *mut c_void,
}

/// `pam_handle_t` 是不透明类型
enum PamHandle {}

#[link(name = "pam")]
extern "C" {
    fn pam_start(
        service_name: *const c_char,
        user: *const c_char,
        conv: *const PamConv,
        pamh: *mut *mut PamHandle,
    ) -> c_int;
    fn pam_end(pamh: *mut PamHandle, status: c_int) -> c_int;
    fn pam_authenticate(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_acct_mgmt(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_strerror(pamh: *mut PamHandle, errnum: c_int) -> *const c_char;
}

// 分配器是 libc 的（PAM 会用 free() 回收），不能用 Rust 的 Box
extern "C" {
    fn calloc(nmemb: usize, size: usize) -> *mut c_void;
    fn strdup(s: *const c_char) -> *mut c_char;
}

/// 对话回调：模块问什么，我们答什么。
///
/// `appdata` 指向密码（`CString::as_ptr()`）。除了 `PAM_PROMPT_ECHO_OFF`
/// （要求输入密码、不回显）外都按"无需回答"处理：`pam_authenticate` 时
/// 用户名已经由 `pam_start` 提供，`PAM_PROMPT_ECHO_ON` 正常不会出现。
extern "C" fn conversation(
    num_msg: c_int,
    msg: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int {
    if resp.is_null() || num_msg <= 0 {
        return PAM_CONV_ERR;
    }
    let password = appdata as *const c_char;

    unsafe {
        // 一次性分配整个响应数组，PAM 用 free() 回收
        let out = calloc(num_msg as usize, std::mem::size_of::<PamResponse>())
            as *mut PamResponse;
        if out.is_null() {
            return PAM_BUF_ERR;
        }

        for i in 0..num_msg as isize {
            let message = *msg.offset(i);
            if message.is_null() {
                continue;
            }
            let slot = out.offset(i);
            match (*message).msg_style {
                PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                    if password.is_null() {
                        return PAM_CONV_ERR;
                    }
                    (*slot).resp = strdup(password);
                    (*slot).resp_retcode = 0;
                }
                // 纯提示信息：resp 保持 NULL（calloc 已清零）
                PAM_ERROR_MSG | PAM_TEXT_INFO => {}
                _ => {
                    // 未知样式：交还失败，PAM 会自己清理
                    return PAM_CONV_ERR;
                }
            }
        }

        *resp = out;
    }

    PAM_SUCCESS
}

/// 认证失败的原因。
///
/// 为什么不直接比字符串：`pam_strerror` 返回的是**本地化后**的文本
/// （中文环境里是"认证失败"），拿它做判断在别的语言下就会失效。
/// 所以这里保留错误码，由调用方按 code 决定怎么措辞。
#[derive(Debug, Clone)]
pub struct AuthError {
    pub code: c_int,
    pub message: String,
}

impl AuthError {
    /// 就是密码不对（而不是账户被锁、服务不可用等）
    pub fn is_wrong_password(&self) -> bool {
        matches!(
            self.code,
            PAM_AUTH_ERR | PAM_CRED_INSUFFICIENT | PAM_MAXTRIES
        )
    }
}

fn error_of(handle: *mut PamHandle, code: c_int) -> AuthError {
    let message = unsafe {
        let raw = pam_strerror(handle, code);
        if raw.is_null() {
            format!("PAM 错误码 {code}")
        } else {
            CStr::from_ptr(raw).to_string_lossy().into_owned()
        }
    };
    AuthError { code, message }
}

/// 用 PAM 校验 `user` 的密码。
///
/// 服务名用 `login`（对应 `/etc/pam.d/login`），和 `su`/`login` 走同一套策略，
/// 所以指纹、账户锁定、密码有效期这些系统配置都自动生效。
///
/// **阻塞**：调用方要放到线程里。
pub fn authenticate(user: &str, password: &str) -> Result<(), AuthError> {
    let bad_input = |message: &str| AuthError {
        code: -1,
        message: message.to_string(),
    };
    let Ok(service) = CString::new("login") else {
        return Err(bad_input("服务名非法"));
    };
    let Ok(user_c) = CString::new(user) else {
        return Err(bad_input("用户名非法"));
    };
    let Ok(password_c) = CString::new(password) else {
        return Err(bad_input("密码含非法字符（NUL）"));
    };

    let conv = PamConv {
        conv: Some(conversation),
        appdata_ptr: password_c.as_ptr() as *mut c_void,
    };

    let mut handle: *mut PamHandle = ptr::null_mut();
    let code = unsafe { pam_start(service.as_ptr(), user_c.as_ptr(), &conv, &mut handle) };
    if code != PAM_SUCCESS {
        return Err(error_of(handle, code));
    }

    let auth = unsafe { pam_authenticate(handle, 0) };
    let result = if auth != PAM_SUCCESS {
        Err(error_of(handle, auth))
    } else {
        // 认证通过不代表能用：账户可能过期/被锁/密码需要修改
        let acct = unsafe { pam_acct_mgmt(handle, 0) };
        if acct == PAM_SUCCESS {
            Ok(())
        } else {
            Err(error_of(handle, acct))
        }
    };

    unsafe {
        pam_end(handle, if result.is_ok() { PAM_SUCCESS } else { auth });
    }
    result
}
