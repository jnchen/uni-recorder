# Uni-Recorder

[English](README.md) | 简体中文

桌面操作录制器。它记录点击、输入和滚动，把每个动作绑定到指针下的无障碍元素（输入时则绑定到当前获得焦点的字段），并导出一份步骤日志，供 AI 生成自动化脚本。

这是原生桌面应用，不是网站。

## 记录内容

1. `Alt+R` 开始录制。伴随形象跟随指针，指针下的元素会出现细高亮，旁边的紧凑状态条显示录制状态和步骤数。
2. 普通操作会自动记录。点击、输入和滚动不需要额外快捷键。
3. 把指针停在元素上并按 `Alt+E` 进行标注。伴随形象在左侧，紧凑输入框立即出现在它右侧。输入框未聚焦时是下沉的底色，聚焦后底色更亮，并有清晰的焦点边框。鼠标移开后，刚才悬停的元素仍保持锁定。
4. 输入备注后按 Enter，或者直接说话。语音备注会在停顿后保存。没有第二个确认快捷键。
5. 如果按了标注快捷键但没有输入内容，该元素会存成一个标记（`this matters`）。
6. 再按一次 `Alt+R` 会停止录制并打开复核列表。导出前可以删除误操作、修改备注，并拖动步骤或使用移动按钮调整顺序。
7. 同一字段里连续输入会合并成一步。
8. 没有点击的鼠标移动不会被记录。

每一步会保留应用、进程、窗口标题、角色、名称、平台提供时的 automation id、树路径、边界、值和动作。浏览器提供这些信息时，步骤还会保留 HTML id、标签和 class。如果元素位于已启用 Uni-Recorder 扩展的 Chromium 浏览器中，步骤还会保留 frame 链、页面重新加载后仍能找到同一节点的短选择器，以及用于留档的完整绝对 XPath。密码和其他安全字段会存成已脱敏的输入步骤，不会写入密文。如果应用没有暴露无障碍树，步骤会退回到窗口加坐标，并标记为可靠性较低。

导出会写出两个文件：

- JSON，包含结构化会话，以及 frame 链、短选择器、留档用的绝对 XPath、shadow 路径和 HTML 回退字段
- 一份可读的步骤列表。开头有一段提示，要求 AI 生成自动化脚本或确定性流程，并优先使用元素身份而不是坐标。浏览器步骤在记录到这些信息时会包含 `frame_chain`、`selector`、`xpath`，以及 HTML id、标签和 class。短选择器是优先使用的定位方式。

默认导出目录是 `Documents/uni-recorder`。如果桌面没有配置 Documents 目录，录制器会创建 `~/Documents/uni-recorder`。

## 无障碍后端

这些是真实的平台实现，不是靠坐标或截图来识别元素。

| 平台 | 命中测试 | 说明 |
| --- | --- | --- |
| Windows | UI Automation `CUIAutomation8` / `IUIAutomation2` 的 `ElementFromPoint`，并用 MSAA `IAccessible` 作为补充，通过 `AccessibleObjectFromWindow` 和 `AccessibleObjectFromPoint` 查询 | 使用底层鼠标和键盘钩子 |
| macOS | 在系统级对象和指针下的应用上调用 `AXUIElementCopyElementAtPosition` | 需要辅助功能权限。输入使用 `CGEvent` tap |
| Linux | 通过 D-Bus 使用 AT-SPI，先用窗口坐标调用 `org.a11y.atspi.Component.GetAccessibleAtPoint`，再用屏幕坐标 | 如果某个工具包没有实现该方法，会按组件范围遍历同一棵 AT-SPI 树。X11 和 Wayland 使用同一条 AT-SPI 路径。X11 使用 XInput2。Wayland 的全局输入需要能读取 evdev 设备，或者存在 X11/XWayland 显示 |

输入会绑定到当前获得焦点的无障碍元素，前提是该元素是真实控件，因为光标往往不在指针下面。如果平台只报告窗口边框，录制器会使用上一次可靠的点击目标，然后才使用指针下的元素。点击和滚动绑定到指针下的元素。

备注框打开时，键入的按键会进入备注，不会同时交给指针下的应用。Linux 使用 X11 键盘抓取。Windows 的底层键盘钩子会吞掉这些按键。macOS 的 event tap 会丢弃它们。

## Chromium 扩展

页面重新加载后，浏览器元素的位置会变化，微前端页面还经常把真正的控件放在跨域 iframe 里。无障碍命中测试仍然先执行，并且保持不变。当指针下的元素属于 Chrome、Edge、Chromium、Brave、Opera 或 Vivaldi，并且该浏览器启用了 Uni-Recorder 扩展时，录制器会向扩展请求 DOM 身份。

扩展返回：

- 从顶层页面到拥有该元素的 frame 的 frame 链
- 每一跳 iframe 在其父文档中再次找到该 iframe 的选择器
- 限定在最内层 frame 中的短选择器
- 目标元素以及链上每个 iframe 的完整绝对 XPath
- 如果落点在开放的 shadow root 内，还会返回开放的 shadow host

同源 iframe 使用同一条链。父文档不能读取跨域子文档，所以每个 frame 由自己的 content script 回答。嵌套的跨域 frame 会一跳一跳地跟随。

选择器按下面的顺序缩短，并在拥有该节点的文档或 shadow root 中检查唯一性：

1. 稳定且唯一的 `id`
2. 稳定且唯一的属性：`data-testid`、`data-test`、`data-qa`、`data-cy`、`name`、`aria-label` 或 `placeholder`
3. 从最近的稳定祖先开始的相对 CSS 路径，只有唯一性需要时才加 `:nth-of-type`
4. 以 `//` 开头的相对 XPath

生成的 id 会被排除：以数字开头的 id、UUID、React `useId` 的值，以及含有长数字串的 id。短选择器是优先使用的定位方式。绝对 XPath 会和它一起保存，用于留档，每一跳 iframe 也一样。如果无法构造该 XPath，或者它不唯一，这个字段会留空，步骤会记录原因。shadow root 里的节点没有文档 XPath；步骤会保留 shadow host 路径，并记录这一限制。

如果某个 frame 没有应答，或者无法进入开放的 shadow root，步骤会保留无障碍身份，并把 DOM 选择器标记为 `partial` 或 `unavailable`。录制器不会编造选择器。封闭的 shadow root 无法检查；`elementFromPoint` 会停在 host 上，所以保存的选择器指向这个 host。

### 没有扩展时的 HTML 回退

这些字段来自平台无障碍 API，扩展缺失时仍然可用：

- Linux AT-SPI 对象属性 `id`、`tag` 和 `class`
- Windows UI Automation 的 `AutomationId`，Chromium 用它表示 HTML id，另外还有 IAccessible2 属性 `id`、`tag` 和 `class`
- macOS 用 `AXDOMIdentifier` 表示 HTML id，它和 `AXIdentifier` 不是同一个属性。class 来自 `AXDOMClassList`。浏览器暴露时，标签从 `AXDOMTagName` 读取

### 加载未打包的扩展

1. 构建 `uni-recorder` 并启动一次，或者运行 `uni-recorder hit-test`。录制器会为当前二进制写入 native messaging 清单。
2. 打开 `chrome://extensions`、`edge://extensions` 或对应页面。
3. 打开开发者模式。
4. 选择“加载已解压的扩展程序”，并选中本仓库中的 `extension` 目录。
5. 保持录制器运行。扩展会自行重新连接。

扩展 id 由 `extension/manifest.json` 中的公钥固定为 `cmpknbmpbafhkbhdkgahlmnhbbgcpdno`。

品牌版 Chrome 可能拒绝 `--load-extension`。从扩展页面加载未打包扩展是支持的方式。做自动检查时，Chrome for Testing，或带有 `--disable-features=DisableLoadExtensionCommandLineSwitch` 的 Chrome，可以加载同一个目录。

### 录制器如何找到扩展

录制器监听 `127.0.0.1`，从端口 `17321` 开始，如果被占用就尝试后面的端口。它会把选中的端口写到：

- Linux：`~/.config/uni-recorder/bridge.json`
- macOS：`~/Library/Application Support/uni-recorder/bridge.json`
- Windows：`%APPDATA%\uni-recorder\bridge.json`

Chrome 不允许扩展直接打开这个套接字。扩展通过 native messaging 连接到宿主 `com.uni_recorder.bridge`。Chrome 会以扩展来源作为参数启动 `uni-recorder`；这次调用运行的是 native host，它连接到本机端口，并转发带长度前缀的 JSON。

启动时，录制器会把 native messaging 清单安装到这里：

- Linux：`~/.config/google-chrome/NativeMessagingHosts/com.uni_recorder.bridge.json`，以及对应的 Chromium、Edge、Brave、Opera 和 Vivaldi 目录。用自定义 `--user-data-dir` 启动的浏览器会改为读取该配置目录里的 `NativeMessagingHosts`，所以同一份清单需要复制到那里。
- macOS：`~/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.uni_recorder.bridge.json`，以及对应的 Chromium、Edge、Brave、Opera 和 Vivaldi 目录
- Windows：`%LOCALAPPDATA%\uni-recorder\com.uni_recorder.bridge.json`，以及 `HKCU` 下 Chrome、Edge、Chromium、Brave、Opera 和 Vivaldi 的 native messaging 注册表项

清单里的 `path` 是安装它的那个 `uni-recorder` 二进制。如果移动了二进制，请再次启动录制器，让清单被重新写入。允许的来源只有 `chrome-extension://cmpknbmpbafhkbhdkgahlmnhbbgcpdno/`。

`uni-recorder hit-test X Y` 会打印无障碍目标；如果是 Chromium 窗口，还会打印 DOM 身份。`uni-recorder resolve-dom FILE` 读取已保存的 `dom` 对象，并请扩展再次找到那条 frame 链和选择器。录制器窗口必须在运行，或者 `hit-test` / `resolve-dom` 必须在运行，这样浏览器请求选择器之前，本机桥接已经存在。

### 限制

- 拥有该落点的浏览器必须安装并启用扩展。否则步骤会保留无障碍身份和 HTML 回退字段，并把 DOM 选择器标记为 unavailable。
- 屏幕坐标到页面坐标的映射，会把录制器的设备像素点转换成 CSS 像素，并使用浏览器窗口位置加工具栏尺寸。在 Linux 上，Chrome 报告的窗口高度包含底部边框，定位时会考虑这一点。落在浏览器界面上、公式看不到的书签栏上，或者经过变换的页面上的点，仍然可能对不上。
- URL 相同的多个 iframe 按 frame 顺序配对。iframe URL 不同，或者 iframe 选择器唯一时，结果更可靠。
- `chrome://`、Chrome 网上应用店，以及其他禁止 content script 的页面，无法解析。
- 桥接同一时间只接受一个 native messaging 连接。请只启动一个录制器。
- Windows 和 macOS 的 HTML 回退已经写在对应平台后端里。验证扩展的那次 Linux 会话没有执行它们。

## 在 Windows 上构建和运行

作者的机器是 Windows。安装带 MSVC 工具链的 [Rust](https://rustup.rs)，以及带 C++ 工作负载的 Visual Studio Build Tools。

```bat
rustup default stable
cd uni-recorder
cargo build --release
target\release\uni-recorder.exe
```

Windows 10 或 11 不需要额外安装 UI Automation。录制器会创建 `CUIAutomation8`，使用 `IUIAutomation2` 的超时设置，并始终查询 MSAA `IAccessible` 作为补充。如果较旧的应用只暴露 MSAA，步骤会写明这一点。

可用的检查：

```bat
target\release\uni-recorder.exe status
target\release\uni-recorder.exe hit-test 400 300
```

`hit-test` 会打印屏幕某一点上的无障碍元素。

## 在 Linux 上构建

```bash
sudo apt-get install -y libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libx11-dev libxi-dev libgl1-mesa-dev
# AT-SPI must be running in the desktop session (at-spi2-core).
export GTK_MODULES=gail:atk-bridge   # helps older GTK apps publish a tree
cargo build --release
./target/release/uni-recorder
```

会话总线必须可达。如果 `DBUS_SESSION_BUS_ADDRESS` 是旧值 `autolaunch:`，Uni-Recorder 会从 `~/.dbus/session-bus` 解析真实套接字。

Wayland：元素命中测试仍然使用 AT-SPI。并不是每个合成器都有可移植的全局键盘和鼠标钩子。如果没有设置 `DISPLAY`，并且当前用户能打开 `/dev/input/event*`（通常需要属于 `input` 组），Uni-Recorder 会读取这些设备。否则无法录制原始输入，并会记录这一限制。设置了 `DISPLAY` 的 XWayland 会话走 X11 路径。

## 在 macOS 上构建

```bash
cargo build --release
./target/release/uni-recorder
```

在“系统设置 → 隐私与安全性 → 辅助功能”中给该二进制授予辅助功能权限。event tap 可能还需要“输入监控”权限。

可选的语音辅助程序：

```bash
swiftc -O macos/SpeechNote.swift -o speech-note
```

把 `speech-note` 放在 `uni-recorder` 二进制旁边，或者设置 `UNI_RECORDER_SPEECH_HELPER`。

## 快捷键和配置

首次启动时创建于：

- Windows：`%APPDATA%\uni-recorder\config.toml`
- macOS：`~/Library/Application Support/uni-recorder/config.toml`
- Linux：`~/.config/uni-recorder/config.toml`

```toml
record_shortcut = "alt+r"
annotate_shortcut = "alt+e"
note_shortcut = "f8"
speech_pause_secs = 1.4
```

Escape 会取消已打开的标注，并且不会存成标记。

按住 `note_shortcut`（默认 `f8`，也可设成 `ctrl+alt+n` 这类组合键）再点击或输入，会给这次操作加备注。快捷键也可在应用内设置页修改，立即生效。

如果配置里仍是以前的默认值 `ctrl+shift+f9` 和 `ctrl+shift+f10`，Uni-Recorder 会把这两项改写成 `alt+r` 和 `alt+e`。你自己改过的快捷键会保留。

录制器窗口使用简体中文。记录下来的页面文字、选择器和 XPath 保持页面和浏览器暴露时的原样。录制和标注期间，窗口会变成透明覆盖层：伴随形象在左侧跟随指针，状态和备注紧挨在它右侧，悬停的元素会被描边，备注输入在紧凑的小条里，而不是表单里。这个小条会写出锁定的元素，并报告语音状态：正在听、识别出的文字，或者语音不可用但键盘输入仍然可用。伴随形象空闲时会轻轻起伏，采集语音时会有反应，备注保存后会显示已保存标记。Enter 保存备注。空的 Enter 会存成标记。Escape 取消。平台语音后端能够转写时，语音备注会在停顿后保存。在这台 Linux 桌面上，语音备注需要本地安装 `whisper` 或 `vosk-transcriber`；键盘输入的备注始终可用。中文使用系统中文字体：Linux 上是 WenQuanYi Micro Hei 或 Droid Sans Fallback，Windows 上是 Microsoft YaHei 或 SimHei，macOS 上是 Hiragino Sans GB、Songti 或 PingFang。复核步骤可以拖动手柄调整顺序，也可以使用移动按钮。

## 语音

- Windows：SAPI 共享听写。需要安装语音语言包。如果 SAPI 无法启动，键盘输入的备注仍然可用。
- macOS：通过上面的可选辅助程序使用 Speech 框架。能否离线使用，取决于系统语言模型和权限。
- Linux：没有内置的离线识别器。键盘输入的备注始终可用。如果 `PATH` 上有 `whisper`、`whisper-cli` 或 `vosk-transcriber`，并且 `pw-record` 或 `arecord` 能采集音频，语音备注会在本地转写。Uni-Recorder 不会编造转写结果。

## 权限和已知限制

- 密码字段会脱敏。平台把它标为受保护、角色是密码角色，或者无障碍名称明确写着 password 时，该字段会被当作安全字段。
- 有些工具包发布的树不完整。这些步骤会保留当时能拿到的身份，并可能被标为中等或较低可靠性。
- Linux 的 `AccessibleId` 经常为空，Chromium 里也是如此。这时稳定身份是角色、名称和树路径。
- 输入法组字会按平台交给钩子的字符记录。复杂的预编辑过程可能只表现为已经提交的文字。
- 录制器会忽略自己的窗口，避免把复核界面写进日志。
- Wayland 的全局输入有限制，见上文。
- 这次 Linux X11 会话对 Mousepad 做了命中测试：文本区域解析为角色 `text`，Edit 菜单解析为角色 `menu`、名称 `Edit`，两者都通过 `GetAccessibleAtPoint` 得到。
- 同一次会话启用了 `org.a11y.Status.IsEnabled`，在 Google Chrome 157 中加载了未打包扩展，对跨域 iframe 按钮做了命中测试，得到 AT-SPI HTML id `confirm`、选择器 `#confirm` 和 iframe 选择器 `#checkout`。`uni-recorder resolve-dom` 再次找到了这个已保存的选择器。
- 这里的会话类型不是 Wayland，所以 Wayland 的 AT-SPI 路径虽然共用同一套 AT-SPI 代码，但没有在 Wayland 合成器上执行。
- Windows 源码针对 `x86_64-pc-windows-gnu` 做了编译检查。当时没有 Windows 桌面，所以没有执行 UI Automation、MSAA、IAccessible2、底层钩子、SAPI 和 Windows native messaging host。
- macOS 没有在这里编译或运行。用于 Mac 构建的 Accessibility、event tap、语音辅助程序和 macOS native messaging 源码都在仓库里。
- Windows、macOS 和 Linux 都需要 Chromium 扩展这条路径。无障碍命中测试仍然先执行。如果浏览器启用了未打包扩展，扩展随后会把同一个屏幕点解析成选择器和 iframe 链。

## 测试

```bash
cargo test
```

不依赖图形界面的覆盖包括：输入合并、密码脱敏、JSON 导出、可读导出和快捷键解析。在带有 AT-SPI 的 Linux 桌面上，命中测试的集成测试会连接正在运行的无障碍总线。

## 交叉编译检查

在 Linux 上，并且已安装 MinGW 目标时：

```bash
rustup target add x86_64-pc-windows-gnu
cargo +stable check --target x86_64-pc-windows-gnu
```

这会检查 Windows 源码。日常使用的发布版二进制仍应在 Windows 上用 MSVC 工具链构建。

## 许可证

本项目采用 MIT 许可证。详见 [LICENSE](LICENSE)。
