# 墨家输入法 / Mojia IME

> 这是输入法子系统的文档。代码在本仓库的 `crates/mojia-ime-*`（原来的
> `mojia_ime` 仓库已经并入 `mojia`，历史保留）。
>
> 输入法和桌面共享一个 Cargo workspace：`cargo build` 一次全编，
> `cargo test --workspace` 一次全测。

跨平台中文输入法，Linux 首发。Linux 前端是 **IBus 引擎**（GNOME 首选），
候选窗交给系统面板，不做自绘。

```
GTK/Qt/Electron 应用
        │  IBus
        ▼
   ibus-daemon ── spawn ──► mojia-ime-engine (D-Bus 组件)
                                 │
                                 ▼
                            mojia-ime-core（引擎逻辑）
```

没有常驻 daemon，没有私有 socket，没有自定义 IPC 协议：**D-Bus 就是 IPC，
ibus-daemon 就是进程管理器**。

同一个核心还有第二个前端：**`mojia-ime-wayland`**，直接说 Wayland 原生的
`zwp_input_method_v2`（MOJIA 桌面，以及任何实现该协议的合成器）。两个前端共用
`mojia-ime-session`，按键语义只有一份实现：

```
                         ┌── mojia-ime-engine  (IBus / GNOME / KDE)
PinyinEngine ── Session ─┤
                         └── mojia-ime-wayland (zwp_input_method_v2 / MOJIA)
```

设计记录：[docs/wayland-frontend.md](docs/wayland-frontend.md)。

### 引擎 ↔ 面板同步模型

每个 IBus input context 只有一个 `PinyinEngine`，它是唯一权威状态。
`ProcessKeyEvent` / `PageUp` / `CandidateClicked` / 属性切换等入口都同步调用
核心，然后由同一个 `render()` 把「预编辑 + 当前页候选 + 属性」投影成 IBus
信号，并且只发送与上一次不同的部分。因此面板永远看到同一份快照：
不会出现「候选来自上一次输入、预编辑来自这一次」的撕裂，也不可能在提交之后
再弹出陈旧候选窗。

这与 ibus-rime 的形状一致：`process_key` → `update_ui()`，UI 是状态投影而不是
事件流。按键路径上不做磁盘 I/O，也不等待后台线程。

用户词库（`~/.local/share/mojia/ime/userdb`）在进程内只有一份，由所有 input
context 共享；学习只发生在**真正的候选**被选中时（裸编码上屏不学习），落盘由
后台线程每秒检查脏标记后完成。

### 密码框

引擎实现了 `org.freedesktop.IBus.Engine` 的 `ContentType` 属性。客户端（GTK/Qt）
在密码框里会通过 `SetContentType` 报告 `IBUS_INPUT_PURPOSE_PASSWORD` / `PIN` 或
`IBUS_INPUT_HINT_PRIVATE`，ibus-daemon 再以 `Properties.Set` 转给引擎：

- 引擎强制 ASCII、丢弃未完成的组词（绝不把半截拼音上屏），面板指示器变 `A`；
- 该字段内的按键**一律返回 false**，由应用自己插入拉丁字符，不经过组词；
- 离开该字段后恢复用户原来的中/英模式（不写回配置）。

## 仓库结构

```
crates/mojia-ime-core     输入法核心（librime 架构的 Rust 实现，迁移自 tapkey-core）
crates/mojia-ime-config   配置与 XDG 路径（`~/.config/mojia/ime`）
crates/mojia-ime-session  前端无关的 Session：按键进、Action 出、View 投影
crates/mojia-ime-ibus     IBus 前端：Factory + Engine 对象，只做协议适配（bin: mojia-ime-engine）
crates/mojia-ime-wayland  Wayland 前端：zwp_input_method_v2 + 自绘候选窗（bin: mojia-ime-wayland）
crates/mojia-ime-cli      离线维护命令（词典编译、数据检查）
crates/mojia-ime-settings GTK4 首选项对话框
data/ime/mojia.xml      IBus component 定义
data/ime/mini.dict.yaml 最小词库，保证 clone 下来即可跑
docs/                  设计记录
```

## 构建

```bash
# 在仓库根目录
cargo build --release
cargo test -p mojia-ime-ibus          # 协议/编码 + 端到端拼音冒烟测试
cargo test -p mojia-ime-core          # 引擎核心（292 个）
```

依赖：Rust 1.75+，Linux 下运行需要 `ibus`（`ibus-daemon`）。
首选项对话框用 GTK4，构建时需要开发头文件：

```bash
sudo apt install libgtk-4-dev
```

核心不依赖 GTK/Qt，也不依赖 X11/Wayland 头文件；只有 `mojia-ime-settings` 链接 GTK4。

## 运行（本地开发，无需 root）

```bash
# 1. 编译词典到 ~/.local/share/mojia/ime
cargo run -p mojia-ime-cli -- deploy --mini
#    或者使用自己的 rime 词典：
#    cargo run -p mojia-ime-cli -- deploy --dict path/to/rime_ice.dict.yaml

# 2. 启动引擎并注册到当前 ibus-daemon
#    这是开发用的自注册；正式安装见下一节
cargo run -p mojia-ime-ibus -- --register

# 3. 切换引擎
ibus engine mojia

# 4. 端到端自检（模拟普通应用经由 ibus-daemon 输入 nihao）
mojia-ime-cli selftest
```

`mojia-ime-engine --print-bus-address` 会打印它找到的 IBus 私有总线地址
（IBus 默认不用 session bus，而是 `~/.cache/ibus/dbus-*`）。

## 运行（MOJIA / 原生 Wayland 合成器）

不需要 `ibus-daemon`，直接说 `zwp_input_method_v2`：

```bash
# MOJIA 会话会自动拉起它；手动跑：
WAYLAND_DISPLAY=mojia-0 cargo run -p mojia-ime-wayland
# 看协议流
WAYLAND_DISPLAY=mojia-0 WAYLAND_DEBUG=1 cargo run -p mojia-ime-wayland 2>&1 | grep zwp_input
```

候选窗由输入法自绘（wl_shm + ab_glyph），位置由合成器按光标矩形决定。
设计、限制与排错见 [docs/wayland-frontend.md](docs/wayland-frontend.md)。

## 安装（系统级）

```bash
./scripts/install-ime.sh                    # 使用内置 mini 词库
./scripts/install-ime.sh path/to/rime_ice.dict.yaml
```

脚本会：装二进制到 `/usr/local/bin`、写 `/usr/share/ibus/component/mojia.xml`、
以当前用户身份部署词典、重启 ibus。之后在
GNOME 设置 → 键盘 → 输入源 → 添加「中文 (墨家输入法)」。

等价的手工步骤：

```bash
cargo build --release
sudo install -Dm755 target/release/mojia-ime-engine /usr/local/bin/mojia-ime-engine
sudo install -Dm755 target/release/mojia-ime-cli    /usr/local/bin/mojia-ime-cli
sudo install -Dm644 data/ime/mojia.xml          /usr/share/ibus/component/mojia.xml
mojia-ime-cli deploy --mini
ibus restart
```

> `ibus-daemon` 启动组件时**不查 PATH**，所以 component XML 里的 `<exec>`
> 必须是绝对路径；换 `PREFIX` 时请同步改 `data/ime/mojia.xml` 或让脚本替你做。
>
> Ubuntu 上的 ibus 只扫描 `/usr/share/ibus/component`（不扫描
> `~/.local/share/ibus/component`），所以系统注册需要 root。
> `mojia-ime-engine --register` 是无 root 的开发用替代，**只在本次
> ibus-daemon 生命周期内有效**。

## 中英切换

默认行为与 rime-ice 的 `default.yaml` 基本一致，只有 `Shift_L` 刻意不同：

| 按键 | 行为 |
|---|---|
| `Shift_L` | 切换中/英（`noop`：只切模式，正在输入的拼音留在组合里，不上屏） |
| `Shift_R` | 不处理（`noop`） |
| `Caps_Lock` | 切到英文并交给系统（`clear` + `good_old_caps_lock`） |
| `Eisu_toggle` | `clear` |

rime-ice 的 `Shift_L` 是 `commit_code`（单击 Shift 会把正在输入的原始编码
直接上屏）。墨家不用自动上屏，所以改成 `noop`：切到英文后组合仍在，
继续按下的字母按 inline ASCII 追加，空格/回车才提交。

切换后引擎会更新 IBus 的 `InputMode` 属性（symbol：中文模式为 `墨`，
英文模式为 `A`），GNOME Shell 顶栏的输入源指示器随之变化。英文模式下按键
直接返回给应用，不经过组词；如果在组合过程中用 `inline_ascii` 风格切换，
则保留原始 ASCII 预览，组合结束后自动退回中文模式。

切换按键绑定目前硬编码在
`crates/mojia-ime-core/src/gear/ascii_composer.rs`（rime-ice 默认值），
后续接入配置系统后可读取 `default.yaml` 的 `ascii_composer/switch_key`。

## 输入选项菜单

引擎向 IBus 注册的属性（GNOME 会在输入源菜单里渲染成 拼音 / Ａａ / ，。 / 首选项）：

| 属性 key | label | 作用 |
|---|---|---|
| `InputMode` | `拼音` / `Abc` | 中英模式，顶栏 symbol 为 `墨` / `A` |
| `mode.full` | `Ａａ` / `Aa` | 全角字母与数字（提交 `a` → `ａ`） |
| `mode.full_punct` | `，。` / `,.` | 中文模式下 `, . ? !` → `，。？！`，引号自动交替 |
| `setup` | `首选项` | 启动 `mojia-ime-settings` 对话框 |

> **和系统设置的分工**（[docs/22](../22-settings-plan.md) §2.4）：这个对话框是**本引擎自己的**首选项
> （候选数、模糊音、简繁、词库）。系统设置 › 输入法 只管"系统里有哪些引擎、启用哪些、顺序、切换键"，
> 并在每个引擎旁边给一个「首选项…」按钮按 `setup` 路径拉起本对话框。
> 应用 ID 已从 `im.mojia.Settings` 改名为 `im.mojia.ImeSettings`，避免和系统设置 `org.mojia.Settings` 混淆。

标点映射取 rime `symbols.yaml` 中 `half_shape`/`full_shape` 的第一个候选；
`mode.full` 打开时使用 `full_shape` 表并额外把 ASCII 转全角。

**输入法不会自动上屏**：只有数字、空格、回车和鼠标点击才会把组合里的文字
交给应用。组词中按标点时，标点先挂在组合末尾（候选和 preedit 都带着它），
用户选词时一起提交；没有组词时按标点才直接上屏。

配置保存在 `~/.config/mojia/ime/config.yaml`，是墨家自己的格式（不读取
rime-ice 的 `default.yaml` / `*.schema.yaml`）：

```yaml
version: 1

engine:
  processors: [ascii_composer, recognizer, key_binder, speller, punctuator, selector, navigator, express_editor]
  segmentors: [ascii_segmentor, matcher, abc_segmentor, punct_segmentor, fallback_segmentor]
  translators: [punct_translator, script_translator, table_translator@melt_eng, table_translator@custom_phrase, date_translator, lunar_translator]
  filters: [corrector, pin_cand_filter, reduce_english_filter, personal_context, emoji, simplifier, uniquifier]

switches:
  ascii_mode: false
  ascii_punct: false      # false = 中文标点（等价于旧版的 full_punct: true）
  full_shape: false       # 等价于旧版的 full_width
  traditionalization: false
  emoji: false

speller:
  alphabet: zyxwvutsrqponmlkjihgfedcba
  delimiter: " '"
  algebra:
    - abbrev/^([a-z]).+$/$1/
    - abbrev/^([zcs]h).+$/$1/

script_translator:
  dictionary: rime_ice      # 主词典（rime-ice 的 import_tables 在编译期合并）
  enable_completion: true
  enable_sentence: true
  enable_user_dict: true
  initial_quality: 1.2
  # 是否用 bigram 语言模型给组句打分（需要 grammar.bin，见下文）
  grammar: true
  # 组句时每个词的代价：score = Σ ln(weight) − word_penalty × 词数。
  # ln(weight) 不是概率，词越多和越大，所以每个词要付这个代价；
  # 它同时吸收了归一化本该减掉的 ln(总权重)。调小会让长句切成单字。
  word_penalty: 50

# 额外词典：每个实例绑定一份编译好的词典和它自己的权重。
# `table_translator@melt_eng` → 这里的 melt_eng 段。
translators:
  melt_eng:                 # 英文词库（码 = 单词本身）
    dictionary: melt_eng
    initial_quality: 3.0    # 对数权重刻度下校准过的值，见下文
    enable_completion: true # melt → melts/melted/melting
    enable_sentence: false
    enable_user_dict: false
  custom_phrase:            # custom_phrase.txt（码可任意起）
    dictionary: custom_phrase
    initial_quality: 99.0
    enable_completion: false
    enable_sentence: false
    enable_user_dict: false

menu:
  page_size: 7
  max_candidates: 0      # 0 = page_size × 4；一次按键最多物化多少候选
  select_keys: "1234567890"

user_dict:
  enabled: true
  path: userdb

# 置顶候选：编码 → 词语列表（这三个是 rime-ice 的默认值，
# 用来把 custom_phrase 里的 呒/呣 压到 吗/嘛 之后）
pin_candidate:
  pins:
    d: [的]
    m: [吗, 嘛]
    hm: [后面]

# 降低英文候选位置
reduce_english:
  index: 2
  words: []

# 标点与符号：默认与 rime-ice 的 default.yaml / symbols_v.yaml 一致。
# 这里的映射是叠加在数据文件之上的覆盖（单键 → 直接上屏的文本）。
punctuator:
  half_shape: {}
  full_shape: {}

# 候选转换（rime 的 simplifier 组件，mojia 按实例各配一份）
# `s2t` 需要系统 libopencc（Debian/Ubuntu: libopencc1.1 + libopencc-data）。
simplifier:
  opencc_config: s2t        # s2t / t2s / …，或 opencc/ 下的 .json
  option_name: traditionalization   # 对应 switches.traditionalization
  tips: none                # none | char | all（是否把原词作为注释）
  inherit_comment: true

# emoji 数据来自 rime-ice 的 opencc/emoji.json（emoji.txt + others.txt）
emoji:
  opencc_config: emoji
  option_name: emoji        # 对应 switches.emoji
  inherit_comment: false
```

配置带版本号（当前 `version: 2`）：版本 1 的文件在读取时自动迁移——旧的
`dictionaries: [8105, base, ext]` 变成 `dictionary: rime_ice`、
`engine.translators` 补上 `table_translator@melt_eng` / `custom_phrase`、
旧默认写出的空 `pin_candidate.pins` 不再遮蔽新的默认置顶词。更早的
`full_width` / `full_punct` 顶层开关同样在加载时迁移。
配置有严格字段校验，拼错字段会在日志中报错。
路径可以用 `$MOJIA_CONFIG_DIR`（目录）或 `$MOJIA_CONFIG`（文件）覆盖。

引擎在 `FocusIn` 时重新读取该文件，所以改完设置后切换一下输入框即可生效。
修改也可通过菜单项直接完成（会立即写回配置文件）。

## 数据目录

| 路径 | 内容 |
|---|---|
| `$MOJIA_DATA_DIR` | 覆盖数据目录（测试用） |
| `$XDG_DATA_HOME/mojia/ime` | 默认数据目录（通常 `~/.local/share/mojia/ime`） |
| `<name>.prism.bin` / `<name>.table.bin` | 每部词典一对：`rime_ice`、`melt_eng`、`custom_phrase`（旧部署的 `pinyin.*` 仍会被识别） |
| `dicts/*.dict.yaml` | 源词典（从 rime-ice 复制进来，不从其配置目录读取） |
| `symbols_v.yaml` / `punctuation.yaml` | 符号与标点表（rime 同名数据文件，放在数据目录根部） |
| `grammar.bin` | bigram 语言模型（`mojia-ime-cli grammar build` 生成，约 11 MB） |
| `user_grammar.tsv` | 个人词对（上屏时自动累积，可随时删除） |
| `essay.txt` | 训练语料：rime 的词频表（`词<TAB>频次`） |
| `build/` / `userdb/` / `opencc/` | 预留：编译产物、用户词典、转换表 |

导入 rime-ice 的数据（只复制词典、custom_phrase、opencc，不复制它的配置）：

```bash
mojia-ime-cli data import --from ~/.config/ibus/rime
mojia-ime-cli deploy
```

`data import` 会把 `cn_dicts/`、`en_dicts/`、`*.dict.yaml`、`custom_phrase.txt`、
`opencc/*.txt|json` 复制到 `~/.local/share/mojia/ime`，`symbols_v.yaml` /
`punctuation.yaml` / `essay.txt` 复制到数据目录根部，之后引擎只读这个目录。
重复执行默认跳过已存在文件，`--force` 覆盖。

引擎**不在启动路径上编译词典**：`deploy` 离线完成，避免首键卡顿。

### 多词典

rime 把每个 translator 实例绑到**一部词典**上，因为它们的码不是同一套字符：

| 实例 | 词典 | 码 | `initial_quality` |
|---|---|---|---|
| `script_translator` | `rime_ice` | 拼音音节 | 1.2 |
| `table_translator@melt_eng` | `melt_eng` | 英文单词本身 | 3.0 |
| `table_translator@custom_phrase` | `custom_phrase` | 任意串（`m`、`u`、`ig`…） | 99.0 |

它们不能共用一张表：`Dictionary::lookup_words` 会先把码按音节查 prism，
`hello`、`m`、`ig` 在拼音 prism 里根本不存在。所以每部词典编译成自己的
`<name>.prism.bin` / `<name>.table.bin`，各自有 prism 和排序空间，
候选在 `Menu` 层按 quality 归并。

- `deploy` 会按配置里的 `script_translator.dictionary` 和
  `translators.*.dictionary` 找源文件（`dicts/` 下按名字递归查找
  `<name>.dict.yaml` / `<name>.txt`），逐部编译。缺哪部就跳过并提示。
- 主词典（拼音）由 `script_translator.dictionary` 决定，同时供兜底查询和
  用户词典使用；旧部署的 `pinyin.*` 仍能被识别，升级不会丢候选。
- `custom_phrase.txt` 是 rime 的 `tabledb` 文本格式（`词<TAB>码[<TAB>权重]`），
  不需要 `.dict.yaml` 头，由 `compile_table_text` 单独编译。
- 关于 `initial_quality`：rime-ice 的 1.1 / 99 是在 librime 的表权重刻度上写的，
  mojia 统一用 `ln(weight)`，所以 `melt_eng` 取 3.0，让英文整词排在普通词组
  之前、补全候选排在常见汉字之后；`custom_phrase` 仍是 99。
- 补全（`melt` → `melts`/`melted`）由词典自己的 prism 展开最后一个音节，
  候选带 `remaining_code_length`，比整词多扣一档分数。

### 标点与符号

单键标点和 `v` 模式符号都来自数据，不写死在代码里：

- `punctuation.yaml` 的 `half_shape` / `full_shape`，支持 rime 的三种取值：
  `'，'` / `{ commit: '，' }`（直接上屏）、`[ '《', '〈' ]`（候选，取第一个）、
  `{ pair: [ '‘', '’' ] }`（成对，引号自动交替）。
- `symbols_v.yaml` 的 `symbols:`：`vfh` → © ® ℗ …、`vbd` → 、。 「」、
  `v1` → 一 壹 ¹ …。识别模式是 rime-ice 的 `^v([0-9]|10|[A-Za-z]+)$`。
- 没有数据文件时用 rime-ice `default.yaml` 里的映射兜底，所以刚 clone 下来也能用。
- 识别器会在输入**加上当前键**之后才判断模式：`v1` 里的 `1` 不是 speller 字母表
  里的字符，由识别器自己接住（与 librime 的 `Recognizer` 一致），这也顺带让
  URL、邮箱、纯数字输入不被 speller 丢弃。
- `'` 在拼音里是**音节分隔符**（`ni'hao` → 你好），不是标点：只要当前不是在
  新建一段输入的开头，它就并入输入码，不会触发上屏；只有空输入或一次输入刚
  确认完时，`'` 才按引号 `‘` / `’` 交替上屏。
- 组词中按标点**不会**把半截拼音上屏，也不再像 librime 的 `express_editor`
  那样直接把原始编码（`nihao` → `nihao`）填进去：标点先在 `mojia-ime-session`
  里排队，`nihao,` 的 preedit 是 `ni hao，`、候选是 `你好，`，空格/回车/数字/
  点击才真正输出；退格先撤回这个排队的标点。
- 排队期间继续输入（`nihao,` 再打 `hao`）：**什么都不上屏**，标点并入组合变成
  `ni hao，hao`，后面的拼音继续组词；选词时一起提交（试出来的结果是
  `你好，好`）。没有等待中的标点时行为不变。

### 什么键会打开候选框

**什么都没输入时：字母开框，数字和符号不开框。**

| 起始按键 | 行为 |
|---|---|
| 小写 `a`–`z` | 正常拼音，开候选框 |
| 大写 `A`–`Z` | 开候选框，候选就是字母本身（`A` → 候选 `A`），
  不会绕过输入法直接塞给应用 |
| 数字 `0`–`9`、符号 `@ / . -` 等 | 交给应用，不开框（`1password` 直接打出来）|

已经开框之后，数字和符号才作为字面文本进入组合（上一节的规则）；标点按
`mode.full_punct` 转成全角（`,` → `，`）。

**候选框不会是空的**：没有任何词典/翻译器认识这段输入时（`zzzz`），候选就是
用户打的那串文字本身，空格/数字/回车都能选它——永远不需要猜“输入法会不会
把我打的字丢掉”。

### 数字与字面段

组合中、或当前位置无法构成拼音的输入会自动成为**字面段**（`raw`）：

- 纯数字字面段（`40`、`400`）里的数字是文本，继续输入数字不会选词；
- 字面段一旦混入字母/拼音（`40ge`），数字键恢复正常的选词语义，和空格一致：
  `1` 选第一个候选 `40`，`2` 选第二个候选 `40ge`；
- 字面段始终有候选：前缀（`40ge` 里的 `40`）和整段（`40ge`）；
- 空格、数字键、方向键或鼠标都能选择候选；
- **回车不是选词键**：它把已选的候选和原始输入一起上屏（`1` 就是 `1`，不会被
  候选列表里的 `1Password` 顶掉；`40ge` 就是 `40ge`）；
- 选中前缀后，剩余部分继续按拼音组词：`40ge` → 选 `40` → 再选 `ge` 的候选；
- 拼音候选打开时数字仍然是选词键；拼音后要输入字面数字，先用空格/回车上屏；
- **数字超出候选范围时不会被吃掉**：`ni` 只有一个候选时按 `5`，预编辑变成
  `ni 5`，`5` 作为字面文本留在组合里，之后随组合一起提交。

### 混合输入（不改写用户的输入）

墨家是混合输入法：不是拼音的字符一律原样进入组合，不会被转成小写、不会被
自动上屏、也不会被吞掉。

- 组词中按大写字母：`ni` + `A` → 预编辑 `ni A`，`A` 原样保留（候选仍是 `你`），
  之后空格/回车/数字选词时一起提交（`你A`）；
- 组词中按标点：排队，等选词时一起提交（见上一节）；**再按第二个标点时**，
  第一个标点会并进组合（`sp【【`），退格按**字符**删除（一次一个 `【`），
  不会因为组合里出现多字节字符而卡住；
- 数字超出候选范围：作为字面数字进入组合（见上一节）；
- 没有组合时按字母（大小写都算）：开候选框，大写字母的候选就是它自己；
- 没有组合时按数字/符号：不属于输入法，直接交给应用（见上一节）。

```
输入 Hello    → 预编辑 Hello    候选 Hello       （大写字母不开拼音，整词可选）
输入 zzzz     → 预编辑 zzzz     候选 zzzz        （没人认识就返回原文）
输入 ni4      → 选择 ni 的第 4 个候选
输入 ni400    → 预编辑 ni 400   候选 你          （400 作为字面文本留在组合里）
输入 40ge     → 预编辑 40ge     候选 40 / 40ge   （先打 4 现在会直接交给应用，
                                                  这个组合是组合内附加数字的结果）
```

### 预编辑

输入时的预编辑是**按音节分开**的，和 rime 一致：

```
输入 nihao   → 预编辑 ni hao      候选 你好 / 👋 / 拟好 …
输入 nih        → 预编辑 ni h      （未完成的音节保持原样）
输入 xi'an     → 预编辑 xi'an      （用户自己打了分隔符）
输入 hello      → 预编辑 hello     （不是拼音，交给英文词典）
```

英文词（`melt_eng`）和 v 模式符号的候选自带 preedit，直接用它；其余情况由引擎
用词典的 prism 切出音节，再用 `speller.delimiter` 的第一个字符连接，未解析的
尾巴按原样附在后面。光标位置会跟着插入的分隔符一起后移。

选择只覆盖输入前半段的候选时（`woshige` 里选 `我是`），已选中的部分会被确认，
剩下的 `ge` 继续组词：预编辑变成 `我是 ge`，候选窗显示 `个` 等剩余部分的候选，
等最后一段选完才一起上屏（`我是个`）。如果剩下的部分没选就按回车，确认过的部分
用候选文字、未确认的部分用原始输入一起上屏（`ceshipush` 选 `测试` 后回车得到
`测试push`）；回车取的是“用户真正选过的候选 + 原始输入”，候选窗里只是高亮、
没被选中的候选不会顶替原始输入（`1` → `1`，而不是候选首位的 `1Password`）。

### 组句打分

长输入没有整词条目时，引擎在词图上找一条路径当候选（`gear/poet.rs`），打分是：

```
score = Σ ln(weight)　−　word_penalty × 词数
```

- `ln(weight)` 来自词库，`word_penalty` 来自 `script_translator.word_penalty`（默认 50）。
- 这个代价不是凑出来的数字：`ln(weight)` 不是概率，切得越碎和越大，所以每个词
  要付一份代价；它同时顶替了「减去 `ln(总权重)`」这一步归一化，所以量级在几十
  而不是个位数。实测把它调到 14，`nihaozaishanghai` 会变成「你哈哦在上还」。
- 句子组合的回归基线在 `crates/mojia-ime-ibus/tests/sentences.rs`：43 句里 39 句
  是 rime-ice 也给对的答案，另外几行标了 `known error`（它和我们都错），
  每次改打分都逐条看是不是变好。

### bigram 语言模型

词库只记录了「每个词多常用」，没有「哪些词常连在一起」。补上这一层的数据是
`grammar.bin`：

```bash
mojia-ime-cli grammar build          # 默认读 <data>/essay.txt，找不到则用 /usr/share/rime-data/essay.txt
```

- 语料是 rime 的 `essay.txt`（31 万条 `词<TAB>频次`）。不需要散文语料：每个多字词在
  「左右两半都是词表里的词」的每个位置切开，就得到了词对证据（`一起去` → `去|一起`）。
- 输出是一张排序好的哈希表（308k unigram + 270k bigram，11 MB），运行时 mmap +
  二分查找，按键路径上不做分配。
- 打分是**在词典分数之上加一层证据**：

  ```
  score(word | 上一个词) = ln(weight) + 6 × ln P(word | 上一个词)
  ```

  没有把 `ln(weight)` 换成纯条件概率是有原因的：词库有 187 万条，而语料只覆盖
  31 万词，直接替换会让语料里没出现的词失去证据。系数 6 是在 49 句上标定的：
  取 2 时压不动词典（`请问洗手间在那` 改不过来），取 6 能改对且其余 48 句不变。
- 没有 `grammar.bin` 时完全退回原来的打分，行为不变。
- 实测收益：`请问洗手间在那` → `请问洗手间在哪`（语料里 `在哪` 是词）。
  剩下几条长句错误（`在一起去`、`明天的我`）用词频表修不了——它们需要真正的
  散文语料或用户的个人 n-gram（见下）。

### 个人 n-gram

语料不知道「**你**明天常打什么」，所以另外记录用户自己上屏的词对：

- 每次上屏一个真实候选（不是裸编码）时，记录 `(上一个词, 这个词)`。只收中文字词，
  标点、英文串和超过 12 字的长句不会成为上下文——否则提交一整句会把上下文污染成
  一个永远不会再出现的键。
- 存储是 `user_grammar.tsv`（`上一个词<TAB>词<TAB>次数`），可读可删；和用户词典
  共用同一个后台线程落盘，`user_dict.enabled: false` 时整体关闭。
- 两个地方用它：
  1. **候选重排**（`personal_context` 过滤器）：上屏 `明天` 之后，输入 `zai` 时
     `再` 会排到 `在` 前面（前提是这个搭配被上屏过两三次）。重排只作用于前 20 条，
     避免从列表尾部捞出冷僻候选。
  2. **组句打分**：和 `grammar.bin` 的语料证据叠加在同一个刻度上
     （`12 × ln(1+次数)`）。
- 局限：组句层面的个人证据只在**切词方式相同**时生效。`我们明天在一起去吃饭`
  和 `我们明天再一起去吃饭` 切出来的词数不同，词典的短语（`在一起`、`一起去吃饭`）
  权重会压过个人词对——要改这类句子得靠词库/语料，而不是 n-gram。这也是为什么
  候选重排比句子重排更容易看到效果。

### 候选转换（emoji / 简繁）

`emoji` 和 `simplifier` 是同一个转换组件的两个实例，分别在 `engine.filters`
里出现一次，顺序必须早于 `uniquifier`：

```text
... → emoji → simplifier → uniquifier
```

- 每个实例加载**一组** OpenCC 表（rime 的 `opencc_config`）：`emoji.json`
  同时带 `emoji.txt` + `others.txt`，`s2t` 交给系统 libopencc。
  这些表按实例分开缓存，不会把 emoji 混进简繁转换。
- 转换结果是**追加的候选**而不是替换：`nihao` 依次得到
  `你好`、`👋`、`拟好`，与 librime + rime-ice 的一致。
- 两个实例都由 option 开关控制（`emoji` / `traditionalization`），开关关闭时
  过滤器直接透传，不产生任何候选。
- 没有 `opencc/emoji.json` 或系统 libopencc 时只会在日志里警告，不影响输入。

### 词典大小

仓库自带的 `data/ime/mini.dict.yaml` 只有 34 条，只用于冒烟测试。正式使用请部署
rime-ice（或任意 rime `.dict.yaml`）：

```bash
# 推荐：聚合词典（含 8105 字表、base/ext/tencent 等）
mojia-ime-cli deploy --dict ~/rime-ice/rime_ice.dict.yaml
# 或单个分表：
mojia-ime-cli deploy --dict ~/rime-ice/cn_dicts/base.dict.yaml
```

聚合词典的 `import_tables` 会递归展开；`text + weight` 形式的无 code 词库
（如 `tencent.dict.yaml`）会用 8105 字表自动注音。

`base.dict.yaml` 实测 542,882 条，编译约 8 秒，生成的 table 约 19 MB；
mmap 后引擎常驻内存约 16 MB。

## 架构要点

- **一个进程、多个 Engine 对象**：`ibus-daemon` 启动一次 `mojia-ime-ibus`，
  每个输入上下文对应一个 `org.freedesktop.IBus.Engine` 对象。
- **词典共享**：所有 Engine 共享同一个 `Arc<DictionarySet>`（`rime_ice` /
  `melt_eng` / `custom_phrase`），不会按上下文克隆几十 MB 的 prism/table。
- **Table 使用 mmap**：二进制词典是偏移式扁平布局，运行时直接 `mmap`
  查询，不再解析成几十万个小 `Vec`。542k 词条时加载从 0.77s / 144MB RSS
  降到 ~0s / 13MB（见 `docs/migration-from-tapkey.md`）。
- **按键/UI 解耦**：`mojia-ime-core` 只认自己的 `KeyEvent`/`KeyAction`；
  keyval、修饰键、IBus 信号全部在 `mojia-ime-ibus/src/ibus` 里转换。
- **候选分页**：一次按键物化 `page_size × 4` 条候选（`menu.max_candidates`
  可覆盖）。引擎把**整份候选表**发给面板：GNOME Shell 的候选窗自己按
  `page_size` 切页（`nPages = ceil(candidates / page_size)`），并且只有
  `nPages ≥ 2` 时才画 ↑/↓ 翻页按钮——只发一页会让面板把翻页行藏起来。
  `PageUp/PageDown` / `Up/Down` / `-`（上页）/ `=`（下页，rime-ice 的默认
  绑定）都由 selector 处理；翻到已物化窗口之外时 menu 会按页继续 `prepare`，
  并始终领先光标一页，面板的“下一页”按钮才不会提前变灰。
- **查询预算**：单次词典查询每个音节位最多取 4 条路径 × 64 个同音词
  （`dict_loader`），与 rime-ice 的候选总量对齐；组句用更严格的预算。

## 已知限制

- 候选窗口样式完全由系统面板决定（GNOME Shell / ibus-ui-gtk3），不可定制。
- 跨词典的绝对排序与 rime-ice 不是逐条一致：`melt`/`mel` 这类输入下英文整词
  会排在 `木耳领` 之前（rime 相反）。这来自两边权重刻度不同
  （`ln(weight)` vs librime 的表权重），拼音页与英文页各自与 rime 对齐。
- `melt_eng` 编译约 25 秒（23000 个“音节”的 double-array 构建），
  全量 `deploy`（rime_ice + melt_eng + custom_phrase）约 1 分钟。
- 全局引擎对应的那个 engine 对象会随 daemon 存活（正常现象），
  其他输入上下文的 engine 对象在上下文销毁时通过
  `org.freedesktop.IBus.Service.Destroy` 回收。
- 用户词典、云同步尚未接入；emoji / 简繁转换需要在配置里打开对应开关。
- `mojia-ime-core` 仍有大量移植期的 dead code 警告。

## 协议/许可

MIT OR Apache-2.0。`mojia-ime-core` 是 librime（BSD-3-Clause）架构的再实现，
保留上游归属说明。
