# 25 · 虚拟文件系统（mojia-vfs）：能力与架构

> 状态：**规划中**（没有代码）。本文件只回答两个问题：**VFS 必须提供哪些能力**，
> 以及**为了这些能力，架构必须长成什么样**。其余（后端清单、协议字段、迁移步骤、里程碑）
> 都是这两件事的推论。
>
> 这是对 `docs/20-file-manager-plan.md` §2「不自研 VFS」的**有边界的反转**。
> 反转的原因不是"我们能写"，而是**消费者变了**：mojia 有自己的桌面、自己的文件管理器、
> 自己的应用；文件管理器不再寄生在 GIO/gvfs 生态里，于是 VFS 可以只服务于自己人，
> 也就可以按"能力"而不是"POSIX 兼容"来设计。
>
> 相关：`docs/02-architecture.md` §7（IPC 惯例）、`docs/20` §4（分层纪律、分批投递实测值）、
> `docs/21` §4.1（实现只在最底层 crate）、`docs/22` §9（测试纪律）。

---

## 0. 一句话

**VFS 是一个会话内的命名空间服务：把异质的远端/设备/虚拟位置映射成统一地址空间，
并对每个地址诚实声明"能做什么"，然后把数据与事件按句柄交出去。**

它只提供六组能力（§3），也只有四种东西会跨进程流动（§4.2）：
**地址、属性、句柄（fd）、事件**。

---

## 1. 边界：VFS 提供什么，不提供什么

### 1.1 提供（六组能力，§3 展开）

| # | 能力 | 一句话 |
|---|---|---|
| C1 | 命名空间 + 挂载生命周期 | 一个地址空间；挂载/卸载/凭据/空闲/重试 |
| C2 | 枚举 + 属性 + **身份** | 流式列出目录，带属性，**每个条目有稳定 ID** |
| C3 | 句柄 I/O | `open` 返回 fd + 实际权限；之后读写不再提路径 |
| C4 | 变更与传输 | mkdir/rename/delete/trash/symlink；复制移动是**一等公民** |
| C5 | 事件 | 变更通知，**带 ID**，能定位到行 |
| C6 | 横切契约 | `Caps`（能力）、`ErrorKind`（闭集）、取消、进度、超时 |

### 1.2 **不**提供（这些常被误认为 VFS 的一部分，因为 GIO 把它们捆在一起）

| 东西 | 为什么不属于 VFS | 归谁 |
|---|---|---|
| 文件对话框 | 它是**消费者 UI**，与"能不能访问"无关 | `mojia-files` 的一种模式；系统级对话框属 `mojia-portal`（将来） |
| MIME 类型判定/描述文案 | 是"属性的计算"，不是"数据的搬运" | 小工具 crate（`mojia-mime`），后端**可选**调用 |
| 图标 | VFS 只给**图标名字符串** | GTK 的 `GtkIconTheme` |
| 缩略图 | 缓存文件的读写与生成 | `mojia-files`（现状：只读缓存） |
| 打开方式 / 应用关联 | 桌面集成 | `mojia-desktop` 一类的工具 |
| Places / 特殊目录 | XDG 配置文件解析 | 一个小函数 |
| 卷/设备清单、挂载策略 | 已有 `udisks2`（`mojia-udisks`）；VFS 只**接收**它的 mount 请求 | `mojia-udisks` + 设备后端 |
| 书签、最近使用 | 用户数据 | 各自的数据库 |
| FUSE / portal / GIO 兼容 | 给"不认识 VFS 的进程"的**桥** | 独立 bridge crate，可不存在 |
| 回收站目录布局 | 属于 `local` 后端实现细节 + `trash` crate | 后端内部 |

**判断标准（写代码时用它）**：一个东西如果**不需要**"地址 + 句柄 + 事件"就能实现，
它就不属于 VFS。

---

## 2. 需求来源：消费者，而不是"gvfs 有什么"

VFS 的能力表必须从**谁要用**倒推。全仓 + 未来的消费者如下：

| 消费者 | 它对 VFS 的要求 | 推出的架构约束 |
|---|---|---|
| **mojia-files** | 流式枚举 + 属性 + 事件 + 能力 + 全部变更操作 + 进度 + 取消；10 万文件不卡 UI | ① 枚举必须边算边投；② **条目要有稳定 ID**（否则重命名/刷新后选中丢失）；③ **事件要带 ID**（否则只能整目录重读）；④ `Caps` 必须 mount 级一次拿到 |
| **mojia-viewer** | 顺序读、偶尔 seek、写回（旋转/裁切）、用 mtime 做缓存键 | ⑤ `open` 必须在**打开时**告诉实际权限（只读/不可 seek），不能等首次写才失败；⑥ 必须支持"写临时名 + 原子改名" |
| **mojia-web** | 流式下载、把文件交给外部程序 | ⑦ **"落成本地路径"必须是一个显式操作**（`materialize`），不是靠 FUSE 的副作用 |
| **mojia-terminal** | `cd` 进目录、把 cwd 交给子进程 | ⑧ 这是**唯一**必须靠路径的消费者 → 必须有桥；VFS 核心不为它妥协 |
| **mojia-shell** | 卷清单、挂载/卸载、回收站入口 | ⑨ 卷是独立服务；VFS 只收 mount 请求 |
| **第三方程序 / 沙箱** | 只认路径或 URI | ⑩ 同 ⑧：桥（FUSE / portal），不是核心 |
| **未来的同步/索引/备份/搜索** | 只要链接 crate 就能干活，不需要 GTK、不需要会话 | ⑪ 客户端 crate **零 GTK、零会话状态**，可被后台进程复用 |

**这张表得出的唯一结论**：需要"路径"的只有 ⑧⑩ 两类；其余消费者只需要
**地址 + 句柄 + 事件**。所以：

> 路径是外围（桥），不是核心。核心必须围绕**地址、句柄、能力**设计。

---

## 3. 六组核心能力

每组写三件事：**契约**（类型是什么）、**不变量**（实现必须保证什么）、**为什么**。

### C1 命名空间与挂载

```rust
pub struct Location { pub mount: MountId, pub path: VfsPath }
pub struct MountSpec { pub backend: BackendId, pub fields: BTreeMap<String, String> }
```

- **地址永远是 `(mount, path)`，不是裸路径、也不是裸 URI**。URI 只是表示（打印/地址栏/
  书签）；内部一律用 `MountId + VfsPath`。
- `MountId` 会话内唯一、不跨会话持久；持久的是 `MountSpec`。
- 挂载生命周期由**一个**权威管理（`mojia-vfsd`）：`mount / unmount / eject / 凭据 / 空闲退出 / 重试`。
- 匹配规则：spec 完全相等才复用；**唯一例外**是查询缺 `user` 时若已有挂载在该字段上唯一则复用
  （gvfs 的坑：`sftp://host/` 在输用户名前永远匹配不上 `sftp://alice@host/`）。

**不变量**：`(mount, path)` 在 mount 存活期间解析结果稳定；mount 消失 → 所有相关句柄与枚举
立即以 `NotMounted` 结束，不允许"半死不活"。

**为什么**：一旦把 URI 当内部地址，就会出现"字符串比较决定语义"（gvfs 的 mount spec 匹配、
`smb://` 的 domain 解析、`dav+sd` 的 scheme 变体都是这么复杂起来的）。

### C2 枚举 + 属性 + 身份

```rust
pub struct FileInfo {
    pub id: FileId,          // 稳定身份，mount 内唯一
    pub name: String,
    pub kind: EntryKind,     // dir / file / symlink / other
    pub size: Option<u64>,
    pub mtime: Option<Timestamp>,
    pub content_type: Option<String>,  // 后端可选；不填就用扩展名兜底
    pub icon: Option<String>,          // 主题图标名
    pub perms: Perms,                  // 可写/可删/可重命名…（条目级）
}

pub async fn query(&self, p: &VfsPath, a: AttrSet, cx: &Ctx) -> Result<FileInfo, Error>;
pub async fn enumerate(&self, p: &VfsPath, a: AttrSet, out: &mut dyn Sink, cx: &Ctx) -> Result<(), Error>;
```

- **`FileId` 是架构核心**：只有**改名不变**的后端标识才能当 `FileId`——inode+dev（本地）、
  SMB2 FileId、MTP object handle、云盘的 object id。**DAV 的 `getetag` 不是 id**（它每次修改都变），
  DAV 只能用路径合成 id，并靠 `Renamed` 事件把 id 迁过去；etag 只用于 `writeback=DetectVersion`。
- `AttrSet` 是按需位标志：枚举只请求 `docs/20` 那批**廉价**属性；需要逐行昂贵信息（内容探测等）
  一律由调用方按需二次 `query`（`docs/20` 实测：逐行查昂贵属性让 2 万本地文件慢约 3 倍）。
- 枚举是**流式 + 可取消**：首批小、后续批量（沿用 `docs/20` 的 64/512 与 250 ms 合并窗口）。

**不变量**：① 同一 mount 内 `FileId` 在条目存活期间唯一且稳定；② 枚举结束前不得"假装结束"；
③ 部分失败要如实报（前面已投递的行依然有效，`Fail` 单独告知）。

**为什么**：文件管理器的所有麻烦（选中丢失、滚动跳位、缩略图缓存错位、重命名后重复行）
都源于"用 URI 当身份"。先把身份定对，UI 层才可能简单。

### C3 句柄 I/O

```rust
bitflags! { pub struct Rights: u32 { const READ; const WRITE; const SEEK; const TRUNCATE; const APPEND; } }

pub async fn open(&self, p: &VfsPath, want: OpenMode, cx: &Ctx)
    -> Result<Opened, Error>;   // Opened { handle: Handle, rights: Rights, info: FileInfo }
                               // 数据 fd 随 SCM_RIGHTS 一起回来，不在 body 里

pub async fn stat_handle(&self, h: &Handle, a: AttrSet) -> Result<FileInfo, Error>;
pub async fn close(&self, h: Handle);
```

- `open` **返回实际权限**：只读挂载、服务器不允许追加、MTP 不可 seek，都在这里暴露成 `Rights`，
  而不是在第一次 `write`/`seek` 时炸。
- **句柄是 worker 分配的编号，不是客户端进程里的 fd**：数据 fd 在 `open` 时随 `SCM_RIGHTS`
  送过来（两边进程的 fd 号必然不同），之后的 `stat_handle`/`close` 只能传编号。
  读写直接发生在**客户端进程**，worker 不搬数据；`close` 必须显式发一帧——客户端
  `close(fd)` 不会通知 worker，少了这条帧 worker 端就漏一条 fd。
- **句柄之后不再出现路径**：需要元数据用 `stat_handle`（`fstat` 语义），需要改名用 C4 的 rename
  （改名是路径操作，因为它改变地址）。

**不变量**：① `open(WANT_WRITE)` 成功 ⇒ `rights` 含 `WRITE` 且条目可写；② 句柄生命周期内
mount 消失 → 读写得 `NotMounted`，不能挂死；③ 关闭幂等。

**为什么**：这是与 POSIX/gvfs 分野最大的一处。gvfs 的 FUSE 桥把一切退回"每次操作重新解析路径"，
于是能力差异只能靠 `ENOSYS`、并发改名有 TOCTOU、权限只能靠 uid 猜。句柄化把这三件事一次解决。

### C4 变更与传输

```rust
pub struct TransferPlan {
    pub items: Vec<(VfsPath, VfsPath)>,
    pub mode: TransferMode,          // Copy | Move
    pub on_conflict: ConflictPolicy, // Skip | Rename | Overwrite | Ask
}

pub async fn transfer(&self, plan: TransferPlan, prog: &mut dyn Sink, cx: &Ctx)
    -> Result<TransferReport, Error>;
```

- 复制/移动是**一等公民**，不是"客户端读一个写一个"的默认路径：
  - 同一 mount 内：worker 走服务端语义（SMB 的 `rename`、SFTP 的 `rename`、local 的 rename）；
  - 跨 mount：**worker 之间没有中转协议**（它们互不知道对方存在），所以字节由
    `mojia-vfs` 客户端在两个 worker 的 fd 之间搬（`crates/mojia-vfs/src/cross.rs`）。
    语义与同 mount 完全一致：目标端临时名 + 原子改名、逐条如实、可取消、
    **移动在复制成功之后才删源**。
- 其余变更：`mkdir / rename / delete / trash / symlink`，其中 `rename` 单独一条（不是"移动"的
  特例），因为它**改变地址**且常需原子性。
- `materialize(path) -> LocalPath`：把远程**复制**到 staging 目录并返回本地路径。这是"路径交付"的
  唯一入口（viewer/web/外部程序），也是 FUSE 视图的上游。

  **落地之后就是两个副本，两份都可能被改**，所以回写必须是一条写死的规则：

  ```
  10:00  远端 a.jpg (mtime 10:00)  ──materialize──▶  staging/7f3/a.jpg   基线已记下
  10:05  GIMP 打开 staging 路径，用户修改
  11:00  同事在服务器上换了新版本（mtime 11:00）
  11:30  用户 Ctrl+S → staging 变了 → 要上传回远端  ← 此刻两份都基于同一基线改过 = 冲突
  ```

  | `Caps.writeback` | 含义 | 冲突时 |
  |---|---|---|
  | `None` | 不回写（另存后在文件管理器里上传） | 不存在（永远不会盖远端） |
  | `DetectVersion` | 能拿到版本标识（DAV `getetag` / SMB file id+write time / size+mtime） | 基线变过 → **默认保留副本**（`a (冲突副本).jpg`），可配成覆盖/提示 |
  | `ManualOnly` | 判定不了远端是否变过 | 只允许显式上传，上传前必须提示 |

  **三条硬规则**：① **绝不默默覆盖**；② 没有版本检测能力就不许自动回写；③ staging 里
  "有本地修改未上传"必须在 UI 可见（否则用户以为改的就是远端）。

  "什么时候算改完"不能用进程退出（GIMP 是常驻程序）：靠**监视 staging 文件 + 稳定窗口**
  （mtime 静止 ~2 s）并捕捉"写临时名再 rename"的原子保存。

  > 对比：FUSE 视图**没有**这个问题——写是同步的，"最后写的赢"是用户与程序都预期的 POSIX 语义。
  > materialize 之所以特殊，是因为它把一次编辑拆成"下载 → 编辑 → 上传"三个时刻，中间就是冲突窗口。

**不变量**：① 永远不覆盖（除非策略明确 `Overwrite`）；② 复制先写临时名再原子改名，
失败/取消清理临时文件；③ `TransferReport` 逐条如实（成功/失败/跳过/目标名）；④ 全程可取消。

**为什么**：`docs/20` §6.1 已经用 8 条规则 + 测试证明了这套做法是对的，VFS 只是把它从
"GIO 上的编排"变成"后端契约"。

### C5 事件

```rust
pub enum Event {
    Created { id: FileId, path: VfsPath },
    Changed { id: FileId, path: VfsPath },
    Renamed { from: FileId, from_path: VfsPath, to: FileId, to_path: VfsPath },
    Deleted { id: FileId, path: VfsPath },
    Invalid,   // 整目录失效（inotify 溢出、远端重连、无法定位到条目）
}

pub enum WatchCaps { None, Poll(Duration), Names, Ids }
```

- 事件**必须带 `FileId`**（`WatchCaps::Ids`）；只能给名字的后端降级为 `Names`
  （客户端按名字+旧快照对账）；连名字都不稳定就用 `Poll`；完全不支持就 `None`。
- `Invalid` 是一条**诚实的逃生门**：宁可让 UI 整目录重读，也不要编造增量。

**不变量**：① 事件的 `id` 与枚举给的 `id` 同源；② `Renamed` 同时给新旧 id（否则缓存键无法迁移）；
③ `Poll(n)` 的 `n` 是契约的一部分，UI 必须按它刷新。

**为什么**：`docs/20` 实测过 `GFileMonitor` 的重命名折叠与溢出处理是一大坨逻辑；把它变成
`Caps` 的三档，就不需要在每个后端里再写一遍"尽力而为"。

### C6 横切契约

```rust
pub struct Caps {
    pub write: WriteCaps,      // create / rename / delete / trash / symlink / atomic_rename
    pub seek: SeekCaps,        // None | ForwardOnly | Random
    pub append: bool, pub truncate: bool,
    pub watch: WatchCaps,
    pub transfer: TransferCaps,// server_side_copy / server_side_move
    pub writeback: WritebackCaps, // None | DetectVersion | ManualOnly（materialize 回写，见 C4）
    pub links: LinkCaps,       // symlink / hardlink / junction
    pub limits: Limits,        // max_name_len / max_path_len / max_file_size
    pub concurrency: u16,      // 建议并行度（枚举/上传）
    pub auth: AuthCaps,        // none / password / key / oauth / otp
}
```

各能力类型的取值（这就是要写进代码的枚举，不能只留注释）：

| 类型 | 取值 |
|---|---|
| `WriteCaps` | `create` / `rename` / `delete` / `trash` / `symlink` / `atomic_rename`（各自 bool） |
| `SeekCaps` | `None`（只能顺序读，如 MTP）/ `ForwardOnly` / `Random` |
| `WatchCaps` | `None` / `Poll(Duration)` / `Names`（只能给名字）/ `Ids`（能给 `FileId`） |
| `TransferCaps` | `server_side_copy` / `server_side_move`（bool；为 false 时 `transfer` 由 worker 读+写） |
| `WritebackCaps` | `None` / `DetectVersion` / `ManualOnly`（见 C4） |
| `LinkCaps` | `symlink` / `hardlink` / `junction`（各自 bool） |
| `Limits` | `max_name_len` / `max_path_len` / `max_file_size`（`u64`） |
| `AuthCaps` | `none` / `password` / `key` / `oauth` / `otp`（可组合） |
| `Perms`（条目级） | `read` / `write` / `delete` / `rename` / `trash`（bool） |

```rust
pub enum ErrorKind {
    NotFound, AlreadyExists, NotADirectory, IsADirectory, NotEmpty,
    PermissionDenied, ReadOnly, AuthRequired, AuthFailed, HostUnreachable, Timeout,
    NotSupported, NotMounted, Busy, Cancelled, Io, Retry, Other,
}
```

规则（都是硬规则）：

1. **`Caps` 是唯一真源**：UI 的"灰不灰/隐不隐"由它决定，任何窗口都不得自己判断。
2. **后端不得伪装能力**：不支持就 `NotSupported` + `Caps` 里 false；不许"看起来能用，用了才报错"。
3. **`ErrorKind` 是闭集**：每个后端必须把底层错误收敛到 18 个之一；`message` 保留原文给详情。
4. **取消是每请求的**，且取消后**不留半成品**（暂存文件必须清理）。
5. **进度是契约**：长操作必须有 `Sink` 进度帧；没有进度的后端要显式声明。

---

## 4. 架构

### 4.1 四铁律

| # | 铁律 | 违反它的后果 |
|---|---|---|
| **A** | **一个命名空间，多个权威**：地址是 `(mount, path)`；解析只在 VFS 内发生一次 | 各自解析 → 语义分叉（gvfs 的 mount spec 匹配史） |
| **B** | **数据面是句柄，不是路径**：open 之后不再出现路径 | TOCTOU、每次 syscall 重解析、能力差异只能靠 errno |
| **C** | **能力显式、错误闭集**：不做 POSIX 假设，不静默降级 | UI 到处特判后端；用户遇到"看起来能点"的失败 |
| **D** | **桥在外围**：FUSE/portal/GIO 是独立 crate，可以不存在 | 核心为路径妥协 → 又长出一个 gvfs |

### 4.2 唯一形态：1 个权威 + N 个 worker + 1 个薄客户端

**这是唯一形态，没有"库内后端"这个第二形态。** 本地文件也是后端（`local`），与 sftp/smb 完全同等——
只有 worker 的个数与后端类型不同，客户端、协议、API 一个字不变。

（反例就是 gvfs：本地文件由 GLib 的 `GLocalFile` 处理、不在 gvfs 里，于是 metadata、monitor、
trash 三处各要一套"本地特判"。我们不重复这件事。）

```
app（mojia-files / viewer / web / terminal / shell）
        │  链接
        ▼
mojia-vfs   薄客户端：地址/身份/属性类型 + 协议 + 连接复用 + 事件对账
        │   **零后端代码**（只用 std::fs 处理自己的运行时文件：socket / staging / 配置）
        │
        ├── 控制面 vfsd.sock（行分隔 JSON）：挂载表 / 凭据 / worker 生命周期
        ▼
mojia-vfsd  唯一权威（不做 I/O）
        │   spawn（每个后端一个；本地全局一个）
        ▼
mojia-vfsd-local | -sftp | -smb | -dav | -mtp …
        │
        └── 数据面 <mount>.sock（定长帧 + SCM_RIGHTS fd）
                        ▲
        客户端**直连 worker**：枚举走帧，数据走 fd，不经 vfsd
```

三个进程角色，永远如此：

| 角色 | 数量 | 做什么 | 不做什么 |
|---|---|---|---|
| `mojia-vfs`（库） | 每个应用一个 | 协议、地址、事件对账、批量投递、（`materialize`/`writeback` 这类**原语组合**） | 不碰用户文件、不实现后端、不碰 GLib |
| `mojia-vfsd`（权威） | 会话内 1 个 | 挂载表、凭据、worker 生命周期、跨 mount 的 `transfer`/`materialize` | 不做 I/O、不缓存文件内容 |
| `mojia-vfsd-<backend>`（worker） | 每后端一个（`local` 全局一个） | 全部真实 I/O | 不知道别的 mount、不共享状态 |

**代价（必须认）**：本地的 `stat/rename/mkdir` 也变成一次 socket 往返（~10–30 µs）；
`open/read/write` 不受影响（fd 直传）；目录枚举本来就是批量，无感。
换来的是**只有一条代码路径**——没有"本地特判"、没有双栈、没有两套语义。

**为什么 vfsd 不和 local 合一个进程**：`/home` 可能在 NFS/CIFS 上，一个挂死的 `stat` 不能
把"挂载表"这个权威也拖死。权威只做路由与生命周期，永不碰可能阻塞的 I/O。

**跨进程只流动四种东西**：地址、属性、句柄（fd）、事件。凭据与进度是这两个通道上的帧，
不是新通道。

### 4.3 为什么 worker 独立进程

阻塞库（libssh2/libarchive/libgphoto2）、崩溃隔离（一个挂死不该拖死文件管理器）、
凭据隔离、可重启、将来可能接 GPL 不兼容的库。gvfs 二十年前给的理由今天仍然成立，
与"是否兼容 GIO"无关。

### 4.4 为什么控制面/数据面分开

控制面低频、可读、可 `nc` 调试（`mojia-comp` 的惯例）；数据面高频且有 fd，必须定长帧。
把高频数据塞进 JSON 行是自找麻烦——这正是 gvfs 用私有 socket 的原因。

### 4.5 桥：外部程序怎么访问我们的命名空间

外部程序只能吃两种东西：**本地路径**，或**它自己能解析的 URI**。GIMP 这类 GTK 程序解析
`sftp://` 用的是**它进程内的 GIO = gvfs**，不是我们的 VFS——把 URI 传给它，它会自己再挂一次
（另一套凭据/会话），文件内容可能对得上，但**不是我们的挂载**（我们的空闲退出、事件、错误
语义都管不到）。因此对外部程序只有两种语义，没有第三种：

| 语义 | 机制 | 覆盖什么 | 代价 |
|---|---|---|---|
| **把文件搬过去** | `materialize`（C4 的能力，就在核心内） | 打开一个文件、编辑、存回 | 副本期间可能分叉；回写冲突必须显式定义 |
| **把命名空间挂过去** | FUSE 视图（本节的桥） | “在树里工作”：终端、`cp`、编辑器、GIMP 的对话框 | POSIX 会压扁能力（只读/不可 seek 只能靠 errno） |

**为什么不用 GIO 扩展模块**（这是“让 GTK 程序解析我们的 URI”的正统手段，已否决）：
把我们的代码放进**每一个** GTK 应用的进程，SFTP 一慢就卡死宿主；只覆盖 GIO 程序；还多背一套
GLib 模块 ABI。FUSE 用独立进程拿到同样的覆盖度，并多一层崩溃隔离。

**结论**：只要承诺“外部程序能访问我们命名空间里的文件”，
**FUSE 是唯一既不进别人进程、又不限程序类型的机制**。它不是“第二套文件系统”，而是
**同一命名空间的投影**：同一个 worker、同一套凭据、同一套事件——所以桥只能作为数据面协议的
**下游消费者**存在，不得自己重新实现连接逻辑（否则就会出现“浏览器里挂着、`ls` 里是另一份连接”）。

| 桥 | 给谁 | 时机 |
|---|---|---|
| `materialize`（**不是桥**，是 C4 能力） | viewer/web/外部程序 | C4 就有 |
| FUSE 只读视图 | 终端、`cp`、编辑器、GTK 程序 | **一旦要求“外部程序可访问”就必须有**（V5） |
| FUSE 可写 | 外部程序存回 | 后端 `Caps` 支持写时，逐个启用 |
| portal 后端 | 沙箱应用（`FileChooser`/`Documents`） | 另立文档；注意 Documents portal 本身就是 FUSE |

---

### 4.6 与显示层无关（硬约束）

**`mojia-vfs` 里不允许出现任何 GLib/GTK/主循环概念**：没有 `glib::MainContext`、没有
`idle_add`、没有"回调在 UI 线程上跑"的假设。理由：VFS 是**后台服务 + 通用客户端库**，
将来会被同步引擎、索引器、CLI、非 GTK 组件复用；一旦绑上主循环，这些消费者就得各写一套桥。

分层如下（**桥由消费方写，不由 VFS 写**）：

| 层 | 有什么 | 没有什么 |
|---|---|---|
| `mojia-vfs`（核心） | 地址/身份/属性/能力/错误类型；**内部**一条专用 runtime 线程驱动 socket；请求返回**句柄 + 完成通知**（`wait()` 阻塞取，或当 `Stream`/`Future` await） | GLib、GTK、主循环、`spawn_local`；**公开 API 不出现任何 tokio 类型**；**没有任何后端代码（本地也不在库内）** |
| `mojia-files`（GTK 应用） | 把完成通知**经自己的 `MainContext`/channel 搬回主线程**（约 10 行胶水） | 不把 GLib 类型传进 `mojia-vfs` |
| `mojia-vfsd` / worker / FUSE 桥 | 纯后台，只依赖 tokio | 不依赖任何显示栈 |
| 凭据提示 | VFS 只发 `CredentialsRequest` 帧 | 不弹窗（弹窗在调用方进程） |

**一条推论**：没有 UI 的消费者（同步引擎）碰到 `AuthRequired` 必须**如实失败返回**，
由 UI 侧的用户动作去完成认证——绝不为了"能弹窗"把 GLib 拖进 VFS。

**怎么做到"不暴露 runtime"**：完成通知用与执行器无关的 channel（`futures::channel` /
`async_channel`）实现，所以它的 `Future` 能在 tokio、GLib（`glib::spawn_local`）、
或一个裸 `block_on` 里被 poll。tokio 只存在于内部，和 socket 一起关在 runtime 线程里。

---

## 5. 类型与协议

### 5.1 公开类型（`mojia-vfs`）

| 类型 | 作用 | 关键点 |
|---|---|---|
| `Address` | `MountSpec` + `VfsPath` | 地址栏/书签的解析结果；**还没**换到 `MountId` |
| `Location` | `(MountId, VfsPath)` | 内部地址；URI 只用于展示 |
| `MountSpec` | 可比较/可哈希/可持久化 | 匹配规则见 C1 |
| `FileId` | mount 内稳定身份 | 后端原生优先，否则合成；重命名由事件迁移 |
| `FileInfo` | 枚举/查询结果 | 属性按 `AttrSet` 填，缺的留 `None` |
| `AttrSet` | 位标志 | 昂贵属性单独请求；`MODE`/`OWNER` 要查 passwd/group，不在 `BASIC` 里 |
| `Caps` | mount 能力 | 唯一真源 |
| `Rights` | 句柄权限 | `open` 时给出 |
| `Handle` | 句柄编号 | worker 分配；数据 fd 走 `SCM_RIGHTS` |
| `ErrorKind` | 18 个错误类 | 闭集；`Retry` 只由客户端消费 |
| `Event` | 变更事件 | 带 `FileId`；含 `Invalid` 逃生门 |
| `Sink` | 枚举/进度/事件的统一出口 | `rows / progress / done / fail` |

### 5.2 控制面帧（行分隔 JSON）

| 方向 | 消息 |
|---|---|
| C→S | `Hello{v}`, `Mount{spec}`, `Unmount{spec,force}`, `Eject{spec}`, `ListMounts`, `Credentials{req,fields}` |
| S→C | `CredentialsRequest{req,kind,host,user,retry,error}`, `MountAdded`, `MountRemoved`, `MountGone{reason}` |

**卷不经过 VFS**：卷清单/挂载/弹出由 `mojia-udisks` 直连完成（§1.2），VFS 只在需要时收一个
`Mount{spec}`——否则 VFS 就得一倏维护 udisks 的完整状态机，而那是另一个服务的事。

凭据提示的界面在**调用方进程**（文件管理器弹窗），vfsd 只转发——守护进程不碰 GTK。

### 5.3 数据面帧（定长头 + CBOR body + SCM_RIGHTS）

```
+--------+--------+---------+--------+----------------+-------------------+
| len u32| kind u8| req u32 | flags u16 | body (len)                      |
+--------+--------+---------+--------+----------------+-------------------+
        头部固定 11 字节（len 只是 body 长度）
        fd 走 SCM_RIGHTS（≤4 个）
        MAX_FRAME = 1 MiB；超长要拆帧（`Rows` 可多帧）
        flags 暂未定义；**未识别的 flag 必须忽略**
```

`kind`：`Hello / HelloReply / Query / QueryReply / Enumerate / Rows / End / Fail / Open /
Opened / StatHandle / Close / Mutate / Transfer / Progress / Done / ConflictAsk /
ConflictAnswer / Watch / Unwatch / Event / Cancel / Ping / Pong`。

- `HelloReply` 单独一种：`Hello` 双向都用同一个 kind 的话，接收端无法判断"这是请求还是回答"，
  只能靠 `req` 猜。
- `Done` 与 `End` 分开：`End` 是"枚举完了"（带 `Summary`），`Done` 是"传输完了"（带逐条结果）。
- `ConflictAsk`/`ConflictAnswer`：`ConflictPolicy::Ask` 的**一问一答**（`docs/25` B6 的结论——
  没有这条链路，`Ask` 就是一个永远等不到回答的循环）。
- `Ping`/`Pong`：心跳。没有它，半开的 TCP 连接要等到超时才被发现。

**不用 GVariant**（那是 GIO 的世界）；CBOR 足够，且与行分隔 JSON 互不干扰。

### 5.4 一次 `sftp://` 回车（完整链路）

```
地址栏 "sftp://alice@nas/home"
  → Address::parse  → spec{backend:sftp,host:nas,user:alice}, path=/home
                     （`Address` = spec + path，还没有 mount id）
  → 客户端查挂载表：有 → 直连 worker socket
                    无 → 控制面 Mount{spec}
                         vfsd spawn worker → worker 连 SSH → 要凭据？
                              → CredentialsRequest → 调用方弹窗 → Credentials
                         → 建数据面 socket → Hello（Caps 一起回来）
  → Enumerate(path, ATTRS) → 首批 64 行 → I/O 线程转 Entry → 主循环 append
  → 失败（Timeout/HostUnreachable）→ 地址栏保留、状态栏给原因
```

`Caps` 在 `Hello` 时就拿到，所以**枚举之前** UI 就知道"这个挂载不能重命名/不能回收站"。

---

## 6. 后端范围（决定工作量，不是决定架构）

架构不因后端而变；这张表只回答"先做哪个、砍哪个"。行数是 gvfs 1.63.1 对应源文件规模。

| 后端 | gvfs 行数 | Rust 方案 | 阶段 | 关键 `Caps` 差异 |
|---|---|---|---|---|
| `local` | 1294 | `std::fs` + `statx` + `notify` + `trash` | **V1** | 全能力；`watch=Ids` |
| `sftp` | 6961 | `russh` + `russh-sftp`（备选 `ssh2`） | **V2** | 无 server-side copy；`watch=Poll`；`seek=Random`；**`host_key` 默认 `strict`**（见下） |
| `smb` | 2334 | **`smb2` 0.44**（pipelined、CHANGE_NOTIFY、加密/签名） | V3 | `watch=Ids`（CHANGE_NOTIFY）；server-side copy/move |
| `dav` | 4276 | `reqwest` + `quick-xml` | **不做**（2026-12 决定） | — |
| `ftp`/`ftpis`/`http` | 1982+794 | `suppaftp` / `reqwest` | **不做** | — |
| `mtp` / `gphoto2` / `afc` | 3427+3536+2741 | `mtp-rs` / `gphoto2` / libimobiledevice | **不做** | 设备接入将来走 `mojia-udisks`，不进 VFS |
| `google-drive`/`onedrive` | 4271+2069 | `opendal` | **不做** | — |
| `trash`/`recent` | 1067+818 | 现在由 `mojia-files-core` 直接列本机 Trash | **V1（已有）** | 将来可提升成虚拟挂载 |
| `computer`/`network`/`dnssd`/`wsdd` | 1470+1265+866 | 网络发现 + 卷信息消费（`mojia-udisks`） | **不做**（VFS 只认地址） | — |
| `nfs` / `admin` | 2720+1154 | — | **不做** | — |
| `afp`/`afc`/`cdda`/`burn` | 5780 | — | **砍** | 见下 |

### `sftp` 的服务端公钥校验（默认就开）

`host_key` 是 spec 字段，**默认 `strict`**——不认识的服务器**不连**：

| `host_key` | 行为 |
|---|---|
| `strict`（默认） | 必须已在 `known_hosts` 里且完全一致；不认识/变了都拒 |
| `accept-new` | 不认识的就记下来（像 OpenSSH 的 `StrictHostKeyChecking=accept-new`），**变了的仍拒** |
| `insecure` | 谁都不校验，每次连接都往 stderr 喊一声（这是唯一会告警的档） |

`known_hosts` 字段可以换路径（默认 `~/.ssh/known_hosts`）；测试与多用户环境必须换，
**跑测试永远不许碰用户真的那一份**。拒绝时的错误是 `AuthFailed` + 一句人话
（含主机、端口、文件路径、`SHA256:` 指纹，以及"确认过就加进去"），
因为这是用户唯一能自己修的一类错误。

### 砍掉的那三个是什么

- **`afp`** = **Apple Filing Protocol**：macOS 在 SMB 之前用的文件共享协议（Netatalk，端口 548）。
  Apple 自己已经弃用它（10.9 起默认 SMB），只在老 NAS/老 Mac 上还见得到。
- **`cdda`** = **CD Digital Audio**：把一张**音乐 CD** 的曲目当成 `.wav` 文件列出来
  （gvfs 用 libcdio 读盘）。它不是网络协议，是"设备里的只读内容"。
- **`burn`** = gvfs 的 `burn:///` **暂存区**：你把文件拖进去，再让 gvfs 调用光盘刻录
  工具烧成 CD/DVD。它也不是协议，而是一个"刻录队列"的虚拟目录。

前两个是"没人用了"和"没光驱了"，第三个是"这件事该由专门的刻录应用做，不该塞进文件系统的
命名空间"。三者都不提供任何本仓库需要的能力，所以不进 VFS。

---

## 7. 不属于 VFS 的东西：谁做、什么时候做

（这是上一版把 VFS 写乱的地方，这里一次性钉死。）

| 事项 | 归属 | 阶段 | 说明 |
|---|---|---|---|
| 文件对话框 | `mojia-files` 的一个模式（打开/保存/选目录） | V2 | 它只是**消费者**；系统级一致要等 `mojia-portal` |
| MIME 判定 | `mojia-mime`（globs2 + magic + 描述 XML） | V1 | VFS 只要求后端能填 `content_type` |
| 图标 | GTK | — | VFS 只给名字 |
| 缩略图 | `mojia-files`（只读 `~/.cache/thumbnails`） | 现状 | 不进 VFS |
| 打开方式 | `mojia-desktop`（`.desktop` + `mimeapps.list`） | V2 | 现状临时用 `gio::AppInfo` |
| Places | 一行 XDG 解析 | V1 | 现状用 `g_get_user_special_dir` |
| 卷/设备 | `mojia-udisks` + 设备后端 | V4 | VFS 只收 mount 请求（不代理卷清单，见 §5.2） |
| FUSE 视图 | 独立 crate（桥） | V5 | 只服务"要路径"的消费者 |
| portal 后端 | `mojia-portal`（独立组件） | 另立文档 | FileChooser/Secret/Documents |
| metadata | SQLite（mojia 私有） | V4 可选 | 不读 gvfs 的二进制库 |

---

## 8. 与 `mojia-files` 的迁移

### 8.1 crate 划分

**六层，一次性拆对，以后不再动**（`proto` 不依赖 runtime，`client` 不含后端，
worker 不依赖客户端，传输层不挂在 backend 上）：

| crate | 依赖 | 许可 | 职责 |
|---|---|---|---|
| `mojia-vfs-proto` | `serde`/`serde_json`/`ciborium`（**无 I/O、无 runtime、无 gio**） | Apache-2.0 | 全部公开类型（`Location`/`FileId`/`FileInfo`/`AttrSet`/`Caps`/`ErrorKind`/`Event`）+ 帧编解码 |
| `mojia-vfs-io` | `tokio` + `libc` | Apache-2.0 | 传输层：带 fd 的 `sendmsg`/`recvmsg`（`SCM_RIGHTS`）+ 同 uid 校验。**客户端与 worker 共用**，所以不能挂在 backend 上 |
| `mojia-vfs` | `proto` + `io` + 内部 runtime（**不暴露**） | Apache-2.0 | 薄客户端：`resolve`/`mount`、`Listing`/`Watch`（drop 即取消）、`File`（drop 即 `Close`）、控制面。**零后端** |
| `mojia-vfs-backend` | `proto` + `async-trait` | Apache-2.0 | `Backend` trait + `Ctx`/取消 + worker 骨架（`serve(backend)`）；**不依赖客户端** |
| `mojia-vfsd` | `proto` + `backend` | Apache-2.0 | 权威：挂载表、worker 生命周期（`mojia-vfsd-<backend>` 约定）、凭据经匿名管道转交 |
| `mojia-vfsd-local` / `-sftp` / `-smb` … | `backend` + 各自协议库 | Apache-2.0 | 纯后端（`local`：`std::fs`/`notify`/`trash`；`sftp`：`russh`+`russh-sftp`；`smb`：`smb2`） |
| `mojia-files-core` | `mojia-vfs` + `mojia-udisks` + `glib`（**零 gio**） | MIT OR Apache-2.0 | 排序/过滤/历史/面包屑/格式化/配置 + **ops 编排**（逻辑不动） |
| `mojia-files` | `gtk4` | GPL-3.0-or-later | 不变（本来就没 gio） |

验收就一条命令：`scripts/vfs-check.sh`（files-core 零 gio、客户端零 GTK/GLib、proto 零 I/O、backend 不依赖客户端）。

### 8.2 模块级动作

| 现有模块 | 动作 | 验收 |
|---|---|---|
| `location.rs` | `Location{uri,name,kind}` → `{mount,path,kind}`；`parse` 成为唯一入口 | 现有 23 个单测全绿 + IPv6/转义/别名用例 |
| `entry.rs` | `ATTRIBUTES` 字符串 → `AttrSet`；`Entry{icon: gio::Icon}` → `{icon: String, id: FileId}`；`entry_from_info` → `Entry::from(FileInfo)` | 大目录（7.7 万项）不卡；选中在重命名后不丢 |
| `entry/enumerate.rs` | 源换成 `Vfs::enumerate`；**分批/线程纪律一字不改** | 首批 < 200 ms（热缓存） |
| `ops/*` | `gio::File` → `VfsPath`；`transfer` 调 C4；`guard/names/undo` 零改动 | `docs/20` §6.1 的 8 条安全规则测试全绿 |
| `volume.rs` | `GVolumeMonitor` → `Vfs::volumes()` | 插拔 U 盘侧栏更新 |
| `places.rs` | `g_get_user_special_dir` → `user-dirs.dirs` | 与现在一致 |
| `search.rs` | 递归走 `Vfs` | 同目录结果一致 |
| `integration.rs` | `AppInfo` → `mojia-desktop`（V2 前保留为例外） | 例外有注释与 TODO |

### 8.3 分批与线程纪律（继承自 `docs/20` §4.3）

首批 **64** 行、之后每批 **512** 行、合并窗口 **250 ms**；帧解码与 `FileInfo → Entry`
都在 I/O 线程；主循环只收 `Vec<Entry>`；`Listing` drop 即 `Cancel`。

### 8.4 迁移期允许的 gio 例外

| 例外 | 原因 | 何时消除 |
|---|---|---|
| `gtk::FileDialog` / `GdkFileList` / 拖拽 | GTK 的 I/O 契约就是 `gio::File` | V2（自研对话框） |
| `gio::AppInfo` | 打开方式 | V2 |
| `gtk::gio::Settings` / `SimpleAction` / `Menu` | GTK 应用框架，与 VFS 无关 | 永久 |

CI 检查门：

```sh
# 1) VFS 各 crate 里不许出现 gio
grep -rn "gio::" crates/mojia-vfs*/src && exit 1
# 2) mojia-files-core 的 gio 必须命中白名单
grep -rn "gio::" crates/mojia-files-core/src | grep -v "docs/25 §8.4" && exit 1
```

---

## 9. 里程碑（按能力切，不按"选项"切）

> 编号说明：**能力**用 `C1`–`C6`（§3），**里程碑**用 `V1`–`V5`（本节），两套不要混。

| | 交付的能力 | 验收 |
|---|---|---|
| **V1**<br>形态定稿 + 本地 | **唯一形态**：`proto` + `vfsd` + `local` worker + 薄客户端；能力 `C1`–`C6` 全量；`mojia-files-core` 整体切换 | ① `docs/20` F0–F6 零回退；② 无 `gio`（白名单除外）；③ 7.7 万项不卡、首批 < 200 ms；④ 重命名后选中不丢（`FileId` 生效）；⑤ 8 条安全规则测试全绿；⑥ **形态即终态**：库内零后端代码，后续加后端不改协议/API |
| **V2**<br>远端闭环 | worker 进程 + 跨进程句柄 + 取消/超时/凭据 + `sftp` | ① `sftp://user@host/tmp` 能浏览/读写；② kill -9 worker → 句柄报 `NotMounted`、可重连；③ 吞吐 ≥ gvfs 的 80%；④ `Caps` 在枚举前就正确（只读挂载不能重命名） |
| **V3**<br>传输与事件 | 能力 `C4` 的 `transfer` 一等公民（同 mount 服务端拷贝 + 跨 mount 中转）+ `C5` 的 `Ids`（`smb`） | ① 远程内部复制不走客户端；② 1000 文件复制有逐条报告与取消；③ SMB 的 CHANGE_NOTIFY 能驱动行级更新；④ 跨挂载移动 = 复制+删除且逐条报告 |
| **V4**<br>外部可达 | `materialize` 回写语义（`Caps.writeback` 三档 + 冲突策略）+ FUSE 只读视图（命名空间投影）+ `Caps`→errno 映射 | ① 终端 `cd` 进 `view/<spec>` 能 `ls`/`cat`；② GIMP 能直接打开并保存回远程文件；③ 只读后端在外部程序里如实报 `EROFS`/`ENOSYS`；④ 视图内容与 `vfsd` 挂载表一致（同一 worker，不是第二次连接）；⑤ 编辑期间远端被改时，**不丢数据**（保留副本） |

> **V4 的落地情况（2026-12）**
>
> - `materialize`/`writeback`：已在客户端库（`mojia-vfs::materialize`）落地——它就是 C4
>   原语（`query` + `open` + 写临时名再改名）的组合，不需要新协议帧；`Caps.writeback` 三档
>   按"能检测到什么"如实拒/放，冲突默认落 `a (冲突副本).ext`。
> - FUSE 只读视图：`crates/mojia-vfs-fuse`，布局 `<mountpoint>/<spec-uri>/…`，只依赖客户端
>   （`scripts/vfs-check.sh` 守着：不许自己连后端）。`open` 带写标志报 `EROFS`，
>   后端不支持的动作报 `ENOSYS`。
> - **没做**：FUSE 可写视图（要逐后端定"写穿还是写回"），以及 `materialize` 的
>   "监视 staging + 稳定窗口"自动回写（那属于应用层编排，不是 VFS 契约）。

> **后端范围只有 `local` / `sftp` / `smb` 三个**（2026-12 决定）。dav/ftp/http/mtp/gphoto2/afc/nfs
> 明确不做；`archive` 也不做——"打开一个压缩包"是归档查看器的事（像查看图片、查看 PDF），
> 不是在文件系统里凭空长出一个只读目录树。设备类需求将来由 `mojia-udisks` 提供，
> VFS 只认"已经能寻址的东西"。
> FUSE 视图是独立 crate，不影响这三个后端。

**V1 就是"能替代 GIO 的最小闭环"**；V2 之后才叫"VFS"；V3 之后才"好用"。

---

## 10. 测试

| 层 | 做法 |
|---|---|
| 类型/规则 | 单测 + `proptest`（URI 往返、`MountSpec` 匹配对称性、`AttrSet` 组合） |
| 本地后端 | `tempfile` + `XDG_*` 全部重定向，不碰 `$HOME` |
| 协议 | `UnixStream::pair` loopback：帧往返、半包、`Cancel` 注入、超时 |
| 远端后端 | 本机 sshd（`127.0.0.1:2222`）/ 本机 samba / dav-server；没有就 `#[ignore]` |
| 行为对照 | 用 `gio` 当**对照组**（仅 dev-dependency）：同目录同操作比对结果集与错误分类 |
| 身份与事件 | 专项：重命名 1000 次后 `FileId` 与选中一致；inotify 溢出时收到 `Invalid` |
| 大目录 | `/usr/share/icons`（7.7 万）、`/usr/lib/x86_64-linux-gnu`（4284 项） |

---

## 11. 风险

| # | 风险 | 对策 |
|---|---|---|
| R1 | `FileId` 在无原生 id 的后端只能合成 → 重命名后 id 变 | 事件必须带 old→new；无法携带时降级 `Names` 并让客户端按名字对账 |
| R2 | 能力差异被后端"美化" | `Caps` 与 `NotSupported` 双向校验；测试里覆盖"只读挂载不许写" |
| R3 | 纯 Rust SMB 栈的企业特性差异 | `pavao` 作 worker 备选；错误区分"认证失败"与"协议不支持" |
| R4 | 迁移期 gio 与 vfs 双栈 | 白名单 + CI 检查门；V1 一次切完 |
| R5 | worker 僵尸/泄漏 | 只由 vfsd spawn，统一 `waitpid` + 超时强杀 |
| R6 | 凭据泄漏 | 密码只走控制面帧，日志统一 `[redacted]`；keyring key 不含密码 |
| R7 | 远程没有事件 | `watch=Poll(n)` 写进契约，UI 明示"自动刷新" |
| R8 | worker 出站队列无界：客户端不读时内存涨 | **已修**：行帧有高水位（64 帧），超过就让产行任务小睡；控制帧（`End`/`Fail`）不受水位限制，否则客户端永远等不到结束 |

---

## 12. 明确不做

- GIO 扩展模块、`org.gtk.vfs.*` 协议兼容、`gvfsd-fuse` 替代。
- POSIX 语义兜底（不假装支持 seek/权限/硬链接）；只做 `Caps` 声明的事。
- 把 UI 关注点塞进 VFS：对话框、图标、缩略图、MIME 文案、打开方式、书签。
- AFP、AFC、CDDA、burn、SMB1-only。
- 多用户/远程守护：VFS 是**会话内**服务（与 gvfs 同边界）。

---

## 13. 决策记录

| # | 决策 | 理由 |
|---|---|---|
| D1 | 地址用 `(MountId, VfsPath)`，URI 只做展示 | 避免"字符串决定语义"（gvfs mount spec 的教训） |
| D2 | `FileId` 与 URI 分离，事件带 ID | 选中/缓存/缩略图的正确性都靠它 |
| D3 | I/O 走句柄（fd），open 返回实际 `Rights` | 消除 TOCTOU 与"假装支持" |
| D4 | 复制/移动是一等公民，`transfer` 带报告 | 远程场景的性能与可观测性 |
| D5 | 能力显式、错误闭集 | UI 不再特判后端 |
| D6 | 桥（FUSE/portal）在外围 | 核心不因路径妥协 |
| D7 | 每挂载一个 worker 进程 | 阻塞库、崩溃隔离、凭据隔离 |
| D8 | 控制面 JSON / 数据面二进制帧 + fd | 低频可调试、高频够快 |
| D9 | `mojia-vfs*` 用 `Apache-2.0`；workspace MSRV 抬到 1.90 | 共享层惯例；依赖的真实 MSRV（`smb2`/`mtp-rs` 1.90、`opendal` 1.95） |
| D10 | SMB 用 `smb2`；keyring 用 `keyring-core` + zbus store | pipelined + CHANGE_NOTIFY；纯 Rust 不引 libsecret |
| D11 | 外部程序访问 = `materialize`（单文件）+ FUSE 视图（树）；**否决 GIO 扩展模块** | 模块会把我们的代码放进每个 GTK 进程且阻塞就卡死宿主；FUSE 同覆盖度 + 进程隔离 |
| D12 | FUSE 视图是命名空间的**投影**（同一 worker/凭据/事件），只作为协议下游消费者 | 否则会出现"两套挂载、两套凭据、两套事件" |
| D13 | **`mojia-vfs` 零 GLib/GTK/主循环绑定**，胶水由消费方写 | VFS 要能被后台服务/CLI/非 GTK 组件复用；绑主循环会把同一套桥复制 N 份 |
| D14 | **唯一形态：1 权威 + N worker + 薄客户端；本地也是后端** | 只有一条代码路径；避免 gvfs "本地不在 VFS 里" 导致的 metadata/monitor/trash 三处特判 |
| D15 | 库负责按需拉起 vfsd（connect → 失败则 spawn → 重试一次） | 不让每个应用/会话管理器各自维护"vfsd 起来了吗" |

---

## 14. 参考

| 来源 | 取什么 |
|---|---|
| **KDE KIO** | "桌面自有 VFS"的形态：客户端库 + out-of-process worker + 能力声明 |
| **gvfs 1.63.1**（`~/workspace/gvfs`，LGPL-2.1-or-later） | 每个后端的协议踩坑（sftp 兼容、dav 的锁/etag、trash 的卷内布局）；mount spec 匹配的教训；worker 崩溃=卸载。**只取设计与实测值，代码重写** |
| `docs/20` §4 / §6.1 | 分批投递实测值、8 条操作安全规则 |
| 9P / virtiofs | 句柄化 I/O 与"一次解析"的成熟做法 |
| `opendal` / `smb2` / `mtp-rs` / `russh-sftp` | 后端实现 |
