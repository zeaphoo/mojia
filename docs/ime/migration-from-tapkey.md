# 从 tapkey 迁移到 mojia-ime

记录迁移时的决策、丢弃的东西、以及对 `tapkey-core` 做的必要修复。

## 背景

`~/workspace/xornot/tapkey` 是一个约 2.9 万行的 Rust 输入法原型：

- `tapkey-core`：librime 架构的 Rust 移植（prism / table / syllabifier /
  script_translator / gear pipeline / dict compiler …），**核心资产**。
- `tapkey-protocol`：私有 Unix socket + MsgPack 协议。
- `tapkey-daemon`：Unix socket 后端 + 半成品 IBus 后端（`update_ui()` 只打日志，
  没有真正 emit 信号）。
- `tapkey-freya`：候选窗 UI 静态原型。

## 决策

目标形态：跨平台输入法，Linux 首发，**GNOME 优先**，**不自绘候选窗**。

由此确定：

1. Linux 前端 = IBus 引擎。GNOME Wayland 不允许替换 panel，自绘候选窗在
   GNOME 上不可行；IBus 面板是唯一稳定可用的候选窗。
2. **删掉独立 daemon 与私有 IPC**。`ibus-daemon` 负责拉起/重启引擎进程，
   D-Bus 负责通信。Flatpak 应用也能通过 session/IBus 总线访问引擎，
   私有 `$XDG_RUNTIME_DIR/tapkey/daemon.sock` 做不到这一点。
3. 保留进程边界在 D-Bus：一个 `mojia-ime-ibus` 进程，多个 Engine 对象。
4. 词典编译是离线操作，放进 `mojia-ime-cli deploy`，不进引擎启动路径。
5. 跨平台复用只做在 core：Windows TSF / macOS IMKit 将来各自包一层，
   core 不出现 IBus/X11 类型。

删掉/未迁移：

| tapkey 组件 | 处理 |
|---|---|
| `tapkey-protocol` | 删除，D-Bus 取代私有协议 |
| `backend/unix.rs`、`Backend` trait | 删除，只剩 IBus |
| `SimpleEngine` | 删除，直接用 `PinyinEngine` |
| `tapkey-freya` | 删除，候选窗交给 IBus panel |
| `unsafe impl Send/Sync for TapkeyEngine` | 不迁移，改用 `Mutex<PinyinEngine>` |
| IBus `update_ui()` 只打日志 | 重写为真实信号发送 |

## 迁移中发现并修复的 core 问题

### 1. Table 二进制序列化是空实现

`dict_compiler::save_table` 只写了一个空 index（注释写着 “will be completed in
a follow-up”），`load_table` 直接 `Ok(Table::new())`。也就是说 tapkey 的
“编译词典 → 运行时加载”链路实际是坏的：`deploy` 打印 34 条词条，加载回来 0 条。

修复：在 `table.rs` 增加 `index()` / `string_table()` / `from_parts()`，
`StringTable::from_strings()`，并实现完整的递归序列化
（HeadIndexNode / Entry / PhraseIndex::{Trunk,Tail}）。
新增 `dict_compiler::tests::test_table_binary_roundtrip`。

### 2. 引擎按上下文克隆整本词典

`PinyinEngine.dictionary: Option<Dictionary>`，而 `Dictionary` 的 `Clone`
会深拷贝 prism/table 的 Vec。每个输入框建一个 Engine 就会复制几十 MB。

修复：改为 `Option<Arc<Dictionary>>`，新增
`PinyinEngine::new_with_shared_dictionary` / `with_schema_shared`；
`ScriptTranslator` / `TableTranslator` 同步改为 `Arc<Dictionary>`。

### 3. IBus 序列化缺少 `IBusSerializable` 附件字典

IBus 每个对象的 wire 格式是
`(GTypeName, a{sv} attachments, <类字段…>)`。tapkey 的 `types.rs` 用普通
`#[derive(Type)]` struct 直接编码，字段全部错位。

修复：`mojia-ime-ibus/src/ibus/wire.rs` 用 `StructureBuilder` 手写精确布局，
并加了签名断言测试。注意 zvariant 的 `Value::new()` 对 `Value` 类型会再包一层
variant，所以 attachments 字段必须直接传 `HashMap<String, Value>` 而不是
`Value::from(HashMap)`。

### 4. Table 多音节查询把短语记在了错误的 end_pos 上

`Table::query_multi_syllable` 在 depth==1 时就把 trunk 下的所有短语
（含 2/3 音节词）记到第一个音节的 end_pos 上，导致：
- "nihao" 的候选顺序变成「你」在「你好」之前；
- 依赖 end_pos 的分页/句子生成全部错位。

修复：按音节图逐音节下降 trunk，命中节点时才以当前 graph end_pos
记录 accessor；对超过 `INDEX_CODE_MAX_LENGTH` 的长词按 `LongEntry.extra_code`
在图上继续匹配。新增 `match_extra_code` 辅助函数。

### 5. `ScriptTranslation` 的迭代器从未产出候选

`prepare_candidate()` 在整个文件里**没有任何调用者**，`peek()` 里还留着
"peek 不能调用 &mut 方法"的注释。后果：
- `peek()` 永远返回 None；
- `next()` 只推进源、不准备下一个候选，`exhausted` 永远为 false，
  测试 `test_script_translator_multiple_candidates` 死循环（跑不完）。

修复：`evaluate()` 结束时准备第一个候选；`next()` 在推进后调用
`prepare_candidate()`。现在 6 个 script_translator 测试全部通过。

### 6. 测试 fixture 依赖 monorepo 外部路径

`tests/librime_tests.rs` 用
`CARGO_MANIFEST_DIR/../../../.links/librime/data/test` 找 fixture，
迁移后路径失效，13 个 config 测试从"通过"变成"失败"。
修复：把 fixture（120K）复制到 `crates/mojia-ime-core/tests/data/`，路径改为
`CARGO_MANIFEST_DIR/tests/data`，仓库自包含。

### 7. Table 改为 mmap 扁平布局

原实现把整个表解析成 `Vec<HeadIndexNode>` + 每层小 `Vec` + `StringTable`
（`Vec<String>` 和 `HashMap<String,u32>` 各存一份字符串）。542k 词条实测
加载 0.77s、RSS 144MB，约为文件大小的 9 倍。

新格式（`YSTABLE2`）全部是偏移量：header、两个字符串池、head 数组、
EntryList、Trunk/Tail 节点。`Table::build` 在内存里生成同样的字节布局，
`Table::load` 直接 `memmap2::Mmap` 映射，查询按偏移读取标量，不做
`unsafe` 指针转换，因此也不受限端序影响。

| | 旧实现 | mmap |
|---|---|---|
| table 文件 | 16 MB | 19 MB |
| 加载耗时 | 0.77 s | ~0 ms |
| 引擎 RSS | 144 MB | 13–17 MB |
| 查询 | Vec 索引 | 偏移读取（页按需 fault） |

`prism` 仍是堆上解析（实测仅 15 KB / 410 音节），暂不 mmap。

### 8. 其他

- `Service::create_session()` 总是用 `Dictionary::empty()`，引擎根本不走
  `Service`，直接持有 `PinyinEngine`。
- 新增 `PinyinEngine::choose_candidate(index)`，让 `CandidateClicked`
  可以选择第 10 个以后的候选（数字键只覆盖 1-9）。
- 删掉 `main.rs` 里的 socket 路径/信号处理，改成 `tokio::signal`。
- `ScriptTranslation` 等移植期 scaffolding 仍有很多 dead code；
  `mojia-ime-core/src/lib.rs` 暂时 `#![allow(dead_code, ...)]`，后续清理。

## 端到端验证方式（无需 root）

```bash
mojia-ime-cli deploy --mini           # 写 ~/.local/share/mojia/*.bin
mojia-ime-ibus --register &         # 启动并注册到 ibus-daemon
ibus engine mojia
```

`--register` 通过 `org.freedesktop.IBus.RegisterComponent` 注册组件，仅用于开发；
正式安装仍应把 `data/ime/mojia.xml` 放进 `/usr/share/ibus/component/`。

已验证：

- Factory `CreateEngine` 返回对象路径；
- `ProcessKeyEvent(n i h a o)` 后发出
  `UpdatePreeditText("nihao")` 与 `UpdateLookupTable(["你好","你","你们"])`；
- 候选顺序正确（「你好」优先于「你」）；
- 空格提交后发出 `CommitText("你好")`；
- `RegisterComponent` 后 `SetGlobalEngine mojia` 成功，`GlobalEngine`
  返回正确的 `IBusEngineDesc`。

## 后续

1. 中英切换（`ascii_composer`）已按 rime-ice 默认值实现：Shift_L
   `commit_code`、Caps_Lock `clear`、`good_old_caps_lock`；切换时发送
   `RegisterProperties`/`UpdateProperty`（key `InputMode`，symbol 为
   schema 名首字或 `A`），GNOME 顶栏随之更新。切换按键绑定待接入配置系统。
2. 输入选项属性已加：`mode.full`（全角字母/数字）、`mode.full_punct`
   （中文标点，映射取 rime `symbols.yaml` 首个候选）、`setup`（拉起
   `mojia-ime-settings` GTK4 对话框）。配置在
   `~/.config/mojia/config.yaml`，FocusIn 时重新加载。
3. `org.freedesktop.IBus.Service` 已补：用 `ServiceIface` 包装类型与
   Engine/Factory 注册在同一路径，`Destroy` 时在独立 task 里 unexport，
   规避 zbus "每类型单 interface" 限制与自删除死锁。已实测上下文关闭后
   engine 对象消失（全局引擎对象例外，属正常）。
4. `mojia-ime-cli selftest`：以普通应用身份走 ibus-daemon 验证端到端输入
   （信号用 `gdbus monitor` 观察，因为 ibus 转发的信号 sender 字段是
   well-known name，zbus 的严格解析会拒绝）。
5. table 已 mmap；后续可在词库更大（或 schema 更多）时评估 prism mmap。
6. 用户词典（`~/.local/share/mojia/userdb`）+ 与 core 的 `user_dictionary` 对接。
7. 简/繁转换（需要 OpenCC 或字表数据）；候选页大小、模糊音等更多配置项。
8. Windows TSF / macOS IMKit 适配器；届时应保持 `ibus/wire.rs` 之外零平台依赖。
