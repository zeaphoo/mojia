# Linux 前端选型：IBus vs 自绘候选窗

记录做出 "Linux 首发走 IBus、GNOME 优先、暂不自绘候选窗" 这一决定的依据。

> **2026-11 更新**：MOJIA 桌面需要的 `zwp_input_method_v2` 前端已经落地
> （`crates/mojia-ime-wayland`），它**自绘候选窗**——因为 Wayland 下没有
> "系统面板"可以代劳，而普通窗口又无法自己定位。IBus 前端保持不变。
> 两个前端共用 `mojia-ime-session`。见 [wayland-frontend.md](wayland-frontend.md)。
> 下文的"三条路线"仍然是当时的历史判断，第 3 条（自绘 UI）已被 MOJIA 采用。

## 关键认识

"用 IBus 还是自绘" 不是同一维度的二选一：

- **按键与文本注入**：Linux 上必须通过某个 input method 框架（IBus / Fcitx5 /
  `zwp_input_method_v2`）才能作用于任意应用。
- **候选窗**：只是这个框架之上的一层 UI，可以交给框架面板，也可以自己画。

也就是说"自绘候选窗" = "自己实现/接管前端"，不等于省掉 IBus。

## 三条路线

### 1. 纯 IBus 引擎（选定）

- 只发 `UpdatePreeditText` / `UpdateLookupTable` / `CommitText`。
- 候选窗由 panel 画：GNOME 下是 gnome-shell，其他桌面是 `ibus-ui-gtk3`。
- 优点：GNOME Wayland 上几乎唯一可行；所有 toolkit 通吃；定位/多屏/HiDPI
  由面板处理；工作量最小。
- 代价：候选窗样式不可控；做不了 emoji picker、皮肤、动画等富 UI。

### 2. Fcitx5 addon（将来要自绘时再考虑）

- core 编进 fcitx5 addon，候选窗用它的 classic UI（Wayland 下 layer-shell，
  能贴光标）+ 主题。
- 中文输入法在 Linux 的事实标准（Rime、搜狗）。
- 代价：addon API 是 C++，Rust 需要 cxx/FFI；**GNOME Wayland 是短板**，
  Mutter 对 `zwp_input_method_v2` / input-popup-surface 支持差。

### 3. 自己实现 IM 前端 + 自绘窗

- 等于重写一个 fcitx5，工作量以人年计。
- 候选窗贴光标依赖 `zwp_input_popup_surface_v2`，目前只有 wlroots 系和部分
  KWin 支持，GNOME 没有。
- 只在"只支持 Sway 类环境"时才有意义。

## 决定性约束

1. **Wayland 没有全局坐标**：自绘窗要贴光标必须靠 compositor 提供的
   popup surface，桌面碎片化严重。IBus/Fcitx5 已经解决了这块。
2. **GNOME 不允许替换 panel**：gnome-shell 自己实现
   `org.freedesktop.IBus.Panel`，所以"IBus 收键 + 自绘候选窗"在 GNOME 上
   走不通。
3. **Flatpak/Snap 沙箱**：私有 Unix socket 在沙箱里不可达；IBus/Fcitx5 能用
   是因为走总线。这也是删掉 tapkey 私有 socket daemon 的硬性理由。
4. **跨平台复用的是 core，不是前端**：Rime 的形态 = librime + 每平台一个壳
   （Weasel/TSF、Squirrel/IMKit、fcitx5-rime、ibus-rime）。

## 因此

- Linux：`mojia-ime-ibus` 作为 IBus 组件，一个进程多个 Engine 对象。
- 不自绘候选窗；候选窗样式跟随桌面。
- 将来若必须自绘：优先做 **fcitx5 addon**（KDE/Sway），GNOME 继续用 IBus
  面板；两条前端共享同一份 core。
- Windows/macOS 后续各自做 TSF / IMKit 薄壳，候选窗优先用系统组件。

## 何时重新评估

- 产品明确要求品牌化候选窗；
- 目标桌面转向 KDE/Sway；
- GNOME 开始支持第三方 input popup surface（届时纯 Wayland 自绘才可行）。

## 引擎内部：状态投影，而不是事件流

引擎适配层曾经采用「快路径 + 后台 composer」：D-Bus 线程用
`process_key_fast` 只更新输入，候选由另一个线程的第二个 `PinyinEngine`
计算，再把结果以增量事件的形式发回面板。这个结构被证伪，原因是结构性的：

1. **两份状态**：预编辑来自快路径引擎，候选来自 composer，两者之间没有共同
   的 revision，面板会看到「候选是上一次输入的、预编辑是这一次的」；
2. **无取消**：composer 的单线程 + 结果队列意味着长输入下候选更新会排队，
   实测候选窗冻结 1.4 s，且结果到达时往往已经过期；
3. **提交后又有陈旧事件**：提交时 generation 只在提交完成后才自增，提交过程中
   到达的结果仍被判为新鲜，于是 `CommitText` 之后又发出 `UpdateLookupTable`，
   候选窗在提交后重新弹出；
4. **锁耦合**：composer 持有用户词库读锁做查询，按键线程提交候选需要写锁，
   实测一次按键被阻塞 1.05–1.32 s。

现在（与 ibus-rime 相同）：

- 每个 input context 一个 `PinyinEngine`，`ProcessKeyEvent` 同步调用
  `process_key`；
- 唯一的 UI 出口是 `render()`：从同一个 engine 生成「预编辑 + 当前页候选 +
  高亮」，与上一次投影比较后只发差异；
- 翻页 / 数字键 / 点击全部交给 core 的 `Selector`（页由高亮下标推导），适配层
  不保存任何候选或分页状态；
- 按键路径上不写盘；用户词库进程内共享一份，落盘由后台线程合并。

### 核心侧配套约束

- `UserDictionary::lookup_syllable_graph` 必须剪枝：librime 的 `DfsLookup()`
  用排序游标 `IsPrefixMatch` 剪掉不可能匹配的分支，并有深度上限。逐路径枚举
  未分词输入的 syllable graph 是指数级的（实测单次查询 1.3 s 至 >60 s）。
- 只学习「真正的候选」：`learn_commit` 跳过 `text == input`（回车上屏裸编码、
  `commit_code`），否则裸拼音会被记成自己的候选并永久排在第一位。
- 词典编译**不能截断音码**：`Table` 只索引 3 个音节（`INDEX_CODE_MAX_LENGTH`），
  更长的词组必须放进 tail 并按「额外音码能否在 syllable graph 上走通」决定归属。
  曾经把长码截成 3 个音节塞进同一个节点，于是 输入法匠（shu ru fa jiang）会作为
  `shurufa` 的候选出现，句子合成也会拼出用户根本没打的字
  （`nihaozaishanghai` → 你好再见吧上海）。
- `Table` 的 clone 必须廉价：每次查询会产生上千个 `TableAccessor`，每个都持有
  一份 `Table`。syllabary 是 `Vec<String>` 时每次 clone 深拷贝 400+ 字符串，
  实测让 `zzz` 的一次查询从 0.9 ms 涨到 30 ms。现在它是 `Arc<Vec<String>>`。
