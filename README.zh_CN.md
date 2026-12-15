# F:st

处理文件大多可以归结为两个步骤：浏览、操作——然后周而复始，直到~~彻底累垮~~大功告成。`f:st` 让这个循环变得如它本应如此般自然流畅。

---

<img src=".README.assets/splash.png" alt="按大小排序并筛选出图片的文件列表，附带照片预览" width="747" />

### 浏览

根据你的需要选择视图类型：目录内容、递归搜索、全文搜索、最近访问的文件和文件夹，或者[其他视图](#视图)。

例如：

- **移动文件：** 运行 `x Do` 浏览 `~/Downloads`，输入 `.pn` 筛选出 `png` 文件，按 `ctrl-a + ctrl-x` 剪切全部，按 `ctrl+g` 列出[高频近期（frecent）](https://en.wikipedia.org/wiki/Frecency)目录，输入 `P` 并选中排名第一的 `~/Pictures`，最后按 `ctrl-v` 粘贴。
- **查找旧笔记：** 查看[文件历史](#历史记录history)视图，或直接在全文[搜索面板](#搜索search)中输入笔记里的某个词。

https://github.com/user-attachments/assets/449f09bf-b3fd-49ad-83ad-e7941f5c399f

[^not-mouse]: 当然，键盘也一样

### 操作

通常来说，你对文件做的操作无非是打开、预览、编辑或查看元数据[^metadata]。`f:st` 提供了一个[分发器](#lessfilter)，让主要快捷键可以直接完成操作，而无需你思考*如何*去做。例如，按下右方向键就是直接“步入”：它可以直接进入目录、压缩包和卷，用编辑器打开文件，用查看器打开图片。

至于其他一切操作——如媒体转换、文件对比、发送文件以及其他小众工具——`f:st` 提供了可扩展的上下文菜单。不用担心[下载太多](#菜单menu)：菜单只会显示当前有效的操作；与其他地方一样，随时可以按 `F1` 查看帮助与提示。

> [!NOTE]
> 如果你是从图形界面（GUI）迁移过来的，鼠标支持、丰富/交互式预览和上下文菜单都会让你感到非常熟悉。不过你会注意到一个明显区别，那就是速度：在 `f:st` 中，对整个文件系统进行索引、筛选和排序几乎都是瞬间完成的。

[^metadata]: 图片尺寸、媒体类型、编码等

# 安装

使用安装脚本获取二进制文件（或选择下方的其他方式）

```sh
curl --proto '=https' --tlsv1.2 -fsSL [https://raw.githubusercontent.com/Squirreljetpack/fist/main/install.sh](https://raw.githubusercontent.com/Squirreljetpack/fist/main/install.sh) | sh
```

```powershell
powershell -ExecutionPolicy Bypass -c "irm [https://github.com/Squirreljetpack/fist/releases/latest/download/fist-installer.ps1](https://github.com/Squirreljetpack/fist/releases/latest/download/fist-installer.ps1) | iex"
```

安装必需的依赖项（详细说明见[此处](#依赖项)）：

> [!TIP]
>
> 强烈建议安装这些依赖项（包括 [matchmaker](https://github.com/Squirreljetpack/matchmaker)）并下载一些菜单操作。如果你想先体验完整功能，可以先在[容器](#容器)中试用。

```shell
cargo install fd-find ripgrep
# （可选）
cargo install matchmaker-cli bat eza mediainfo

# 如果没有 cargo，这些工具在几乎所有主流包管理器中都可以直接安装
```

调用方式：

- `fs`：目录导航
- `fs [..paths] pattern`：交互式查找
- `z [query]`：目录跳转（需要配置[Shell 集成](#shell-集成)）

最后，准备好后初始化配置文件，并下载一些[菜单操作](#菜单menu)！

```sh
fs --dump-config
```

---

##### 容器

在容器[^podman]（100MB）中试用 f:st，完全不会影响你的宿主机系统：

```sh
# 隔离沙箱
docker run --rm --network=none -it ghcr.io/squirreljetpack/fist:latest
```

```sh
# 挂载当前目录（带写入权限）的沙箱
docker run --rm --network=none -it --user "$(id -u):$(id -g)" -v "${PWD}:/work" ghcr.io/squirreljetpack/fist:latest /work
```

或者通过 GitHub Codespaces 在你的终端中直接试用：

```sh
# 通过 ssh（无需本地容器，使用 GitHub Codespaces）
unset GITHUB_TOKEN
gh auth login -s codespace,repo
n=$(gh codespace create -R Squirreljetpack/fist 2>/dev/null | tail -1) && gh codespace ssh -c "$n" -- -t 'cd ~/demo && fs'
# 使用完毕后删除：gh codespace delete -c "$n"
```

[^podman]: 使用 Podman 时，将 `docker` 替换为 `podman`，并将 `--user "$(id -u):$(id -g)"` 替换为 `--userns=keep-id`。在没有 Docker 的 macOS 上，可运行 `brew install container && container system start && container run --rm --network=none -it ghcr.io/squirreljetpack/fist:latest`。在 Windows 上，使用 Docker Desktop 并去掉 `--user` 参数。

##### Homebrew

```sh
brew install Squirreljetpack/tap/fist
```

##### AUR

```ssh
yay -S fist-bin
```

##### npm

```sh
npm install -g @squirreljetpack/fist
```

##### Cargo

从克隆的仓库构建[^cargo]：

```sh
git clone [https://github.com/Squirreljetpack/fist](https://github.com/Squirreljetpack/fist)
cd fist
cargo build --release
```

[^cargo]: f:st 依赖于 `.cargo/config.toml` 中的 crate 补丁，因此你必须先克隆仓库，或在运行 `cargo install fist` 之前导出其中的环境变量。

# 命令

### 快捷键概览

- `Up`/`Down`/`ctrl-j`/`ctrl-k`：上下导航（在初始位置按 `Up` 可聚焦当前目录）。
- `Shift-Left`/`Shift-Right`/`ctrl-h`/`ctrl-l`：返回 / 进入。
- `Left`/`Right`：在查询框内移动光标。
- `Enter`：默认（系统）打开。
  - `Alt-Enter`：打印路径 / 备用打开方式。
  - `Ctrl-Enter`：在后台打开。
  - `alt-n`：在编辑器中打开/定位。

<!-- -->

- `ctrl-f`/`ctrl-r`：查找文件 / 搜索文本。
- `ctrl-g`：历史记录视图（文件夹与文件）。
- `ctrl-z`/`alt-z`：撤销 / 重做。

---

- `ctrl-x`/`ctrl-c`/`ctrl-v`：移动、复制、粘贴。
- `delete/shift-delete`：移至回收站 / 永久删除。
- `ctrl-e`：打开菜单。
- `ctrl-q`：打开队列。
- `ctrl-o`/`ctrl-,`：打开选项。

<!-- -->

- `alt-c`/`ctrl-shift-c`：复制路径。
- `alt-shift-o`：选择打开方式（程序）。
- `ctrl-s`/`alt-h`：切换隐藏文件显示。
- `ctrl-d`：切换筛选 / 排序方式。
- `alt-x`：运行 Shell 命令。

---

- `Tab`：切换选中状态。
- `alt-enter`：打印。
- `?`：切换预览。
- `alt-/`：切换[信息型](#lessfilter)预览。
- `ctrl-p`：最大化预览。
- `alt-p`：最大化[扩展](#lessfilter)预览。
- <code>alt-&#96;</code>：跳转到主目录（Home）。
- `ctrl-1`..`ctrl-9`：跳转或直接选中（JumpOrAccept）。
- `alt-space`：聚焦当前目录。

> [!NOTE]
>
> 大多数情况下，你只需要记住前 1.5 节的快捷键即可。随时可以按 `alt-h` 或 `F1` 在帮助界面查看所有可用快捷键。

### 配置

配置文档请参阅 [config.md](https://github.com/Squirreljetpack/fist/blob/main/user_docs/config.md) 和 [mm.md](https://github.com/Squirreljetpack/fist/blob/main/user_docs/mm.md)。

你也可以直接查看源码：[主配置](./src/config/mod.rs)、[视图](./src/config/views.rs)、[样式](./src/config/styles.rs)、[杂项 UI](./src/config/ui.rs)、[Lessfilter](./src/lessfilter/config.rs)、[Matchmaker 配置](./src/run/mm_config.rs)。

[`fs :tool check`](#其他工具) 可以检查你的配置文件和已安装的菜单操作是否存在错误。

# 视图

### 导航（Nav）

不带任何位置参数直接运行 `fs` 即可进入。

<img src=".README.assets/nav-view.png" alt="带有模糊查询和目录树预览的导航视图" width="666" />

进入后，你可以按 `shift-left`/`shift-right`（即 `Back`/`Advance` 操作）进行导航，或从其他视图重新进入。按 `alt-h` 可查看所有可用操作的完整列表。

在第一条结果上按 `up`，或按 `alt-space`，可以在查询栏中聚焦当前目录。按 `down` 或点击某条结果即可退出聚焦。双击的效果等同于 `Advance`。

### 查找（Find）

你可以通过以下方式递归搜索所有文件：

- 使用子命令：`fs :: [OPTIONS] [PATHS]... [PATTERN]`
- 直接带相同参数调用 `fs`
- 或在应用内触发 `Find` 操作（`ctrl-f`）。

<img src=".README.assets/find-view.png" alt="带有模糊查询和 Markdown 预览的查找视图" width="666" />

它与前面的 **Nav** 视图相同，只是展示的列表不同。

### 搜索（Search）

你可以通过以下方式执行全文搜索：

- 使用子命令：`fs : [OPTIONS] [PATTERNS]... [-- <RG_ARGS>...]`
- 或在应用内触发 `Search` 操作（`ctrl-r`）。

在 f:st 中，每条结果都显示两列：文件路径和上下文列[^columns]。

在此视图中，上下文列显示查询匹配项及其周围的上下文。

此视图包含“查询模式”和“筛选模式”，可通过 `ctrl-r` 切换：

- 在*查询模式*下，结果会填充主查询词的所有文本匹配项。
- 在*筛选模式*下，结果会进一步筛选，仅保留匹配筛选词的行。
- 默认情况下，筛选仅作用于主列（第一列）。这让你可以轻松将全文搜索结果限定在特定文件扩展名或路径模式内[^mode-switch]。
- 在查询模式下，多个查询词（结果只需匹配其中之一）用空格分隔。包含空格的查询词可以用单引号括起来；单引号本身可以用 `\'` 转义。
- 默认模式会将查询词视为*正则表达式*（而筛选输入则不会）。

> [!NOTE]
>
> 当对当前选中项执行 `advance`/`execute` 时，匹配的行号和列号会保存在环境变量 `HIGHLIGHT_LINE` 和 `HIGHLIGHT_COLUMN` 中。如果你的 `$EDITOR` 受支持，`Lessfilter::Edit` 操作（`advance` 会分发到此操作）会直接打开文件并跳转到对应位置（你也可以手动配置）。

<img src=".README.assets/search-view.png" alt="带有查询结果和上下文列的搜索视图" width="666" />

[^mode-switch]: 要切换为筛选第二列，输入 `%` 即可（即 `路径筛选 % 上下文筛选`）。

### 流 / 自定义（Stream/Custom）

f:st 还可以通过 `:custom` 子命令（`fs :custom [CMD]...`，命令为空时从 stdin 读取）接收**来自命令或输入流的任意文件列表**，并且所有常规操作均可用：

- 目录遍历
- 相对于当前项/目录的文件创建、编辑、删除及自定义操作
- 增强显示
- 全文搜索
- 可撤销操作
- 预览
- 筛选与排序
- 等等。

你可以在[此处](https://squirreljetpack.github.io/fist-docs/custom-view#a-markdown-notes-manager)找到一个用它构建的完整笔记管理器示例。

<img src=".README.assets/custom-stream.png" alt="列出 Markdown 笔记并带筛选预览的自定义流视图" width="666" />

### 历史记录（History）

f:st 会将你访问过的**文件、目录和应用程序**记录在本地数据库中，并在 `Files`/`Folders`（`ctrl-g`）和 `Programs` 视图中按相关性[^relevance]排序展示。

<img src=".README.assets/history-view.png" alt="列出最近访问文件并带 Markdown 预览的历史记录视图" width="666" />

*Files* 和 *Folders* 视图在集成到你日常访问文件的环境中时最为实用，例如 [Shell](#shell-集成) 或[命令启动器](#依赖项)。

### 暂存箱（Stashes）

`PushStash(name)` 会将当前选中的项目（或在光标未启用时将当前目录）添加到指定名称的暂存箱，`OpenStash(name)` 则切换到该暂存箱视图。暂存箱视图是临时性或由数据库持久化的路径集合，非常适合用作临时草稿区或书签。

<img src=".README.assets/stash-view.png" alt="包含三个暂存条目并带目录树预览的暂存箱视图" width="666" />

默认情况下，`alt-s` 和 `alt-b` 分别绑定到*默认*（临时）和*书签*（持久化）暂存箱的“智能” `Stash(name)` 操作：

- 如果有选中项，则将其推入暂存箱
- 如果你当前就在该暂存箱中，则退出返回
- 否则，进入该暂存箱视图

> [!NOTE]
>
> 结合上下文[菜单操作](#菜单menu)，暂存箱是 f:st 解决跨视图任务（如对比不同位置的文件/文件夹或打包归档）的方案：只需把所有目标推入暂存箱，然后在里面执行操作即可。

### 挂载点（Mounts）

Mounts 视图（`alt-e` → `switch view` → `M`）列出当前活跃及会话中的挂载点：压缩包解压目录、磁盘镜像、外部卷、远程文件系统以及自定义挂载。

<img src=".README.assets/mount.png" alt="列出活跃与历史挂载点的挂载视图" width="666" />

### 程序（Programs）

Programs 视图会自动预填充你系统中已安装的程序，可通过以下方式访问：

- 命令行运行 `fs :o`
- 使用 `open with` [菜单操作](#菜单menu)
- 按下 `alt-shift-o`（`Programs`）

<img src=".README.assets/programs-view.png" alt="带有待打开文件和应用图标预览的程序视图" width="666" />

它可用于为一组指定文件选择启动方式。

### 选项（Options）

每个视图都有一个**选项浮层**（`ctrl-o`），包含[筛选](https://squirreljetpack.github.io/fist-docs/visibility)、[排序](https://squirreljetpack.github.io/fist-docs/sorting)以及其他针对当前视图显示结果的控制项。

<img src=".README.assets/options-overlay.png" alt="带有筛选和排序控件的选项浮层" width="666" />

选择排序方式后，列表会立即重新排序而不会中断当前结果。当前生效的排序键会显示在右侧。

视图还可以配置默认排序。这会对结果应用“软排序”：最终顺序综合考虑了查询相关性和排序顺序。启用软排序时不会显示排序键。在 `Files/Folders/Programs/Search` 视图中，排序始终是软排序：初始顺序仍会忠实遵循排序键。

### 补充说明

可以使用 `Undo/Redo` 操作在视图之间来回切换。

如需了解任意视图的更多信息，可运行 `fs [view] --help`（带对应子命令，如 `:rg`）、打开应用内帮助菜单，或查阅[官方文档](https://squirreljetpack.github.io/fist-docs)。

[^columns]: 在前面的视图中，第二列为空，因此不予显示。

[^relevance]: 频率、近期度以及与查询词的相似度。

# 操作

### 菜单（Menu）

**菜单**（`alt-e`）汇集了当前上下文中所有可用的操作。

<img src=".README.assets/menu-overlay.png" alt="覆盖在文档预览上的操作菜单，列出了复制、移动、重命名和删除等操作" width="666" />

你可以在 `actions.toml` 以及 `actions/` 目录下的文件中添加自定义操作。每个操作由 3 部分组成：

- **Action（动作）**：要执行的 Lua 脚本。
- **Conditions（条件）**：在菜单中显示此操作所需满足的各项条件。
- **Execution（执行）**：控制操作执行方式的参数。

你可以在[此处](https://github.com/Squirreljetpack/fist/tree/main/assets/actions)找到一些官方操作，提供压缩、文件/文件夹对比等上下文功能。只需将它们下载[^download-actions]到 `<FIST_CONFIG_PATH>/actions` 即可启用。

[^download-actions]: 一次性下载全部官方操作包：

    ```sh
    mkdir -p ~/.config/fist/actions && curl -fsSL [https://github.com/Squirreljetpack/fist/archive/refs/heads/main.tar.gz](https://github.com/Squirreljetpack/fist/archive/refs/heads/main.tar.gz) \
      | tar -xz -C ~/.config/fist/actions --strip-components=3 --wildcards '*/assets/actions/*.toml'
    ```

更多信息请参阅[文档](https://squirreljetpack.github.io/fist-docs/menu-actions)。

### 快捷键绑定（Binds）

另一种定义任意执行流程的方式是在你的 [`mm.toml`](https://github.com/Squirreljetpack/fist/blob/main/assets/config/mm.toml) 配置文件[^mm_toml]的 `[binds]` 节中添加绑定。

一个典型的绑定如下所示：

```
"tab" = ["ToggleSelection", "Down"]
```

即将一个按键绑定到一系列操作[^doc-actions]。完整操作列表见[此处](https://squirreljetpack.github.io/fist-docs/actions)，以下几个在自定义时可能会特别有用：

- `Lessfilter`：根据 [lessfilter](#lessfilter) 规则对当前项执行操作。
- `Preview`/`LfPreview`/`RunPreview`/`ShowPreview`：更改预览显示、运行或最大化当前预览。
- `Exec` 系列：运行命令并等待其完成 / 后台运行 / 在分页器中显示输出 / 复制输出 / 将 f:st 替换为该进程（如 `Become($EDITOR {})`）等。
- 下文提到的队列相关操作。

例如，默认的 `mm.toml` 将 `Ctrl-Esc` 绑定为 `Execute($SHELL)`：括号内的字符串会在你的 Shell 环境中执行，让你能够直接从 f:st 的当前目录进入 Shell。

此外，f:st 使用与 [matchmaker](https://squirreljetpack.github.io/matchmaker-docs/11-binds-and-actions) 相同的绑定系统，仅应用专属操作有所不同。这意味着它支持一些小众但很酷的特性，例如不仅可以绑定按键，还可以绑定事件；而且绑定可以是模式限定的，比如仅在特定视图类型下生效。

[^mm_toml]: 运行 `fs --dump-config` 进行初始化。

[^doc-actions]: 本文档中这些操作名均采用代码样式和大驼峰命名（如 `PushStash`）。

### 队列（Queue）

<img src=".README.assets/queue-overlay.png" alt="包含待执行复制和移动操作的队列浮层" width="666" />

**队列**浮层（`ctrl-q`）列出了所有待执行的文件操作。你可以在浮层中编辑、重排、取消、筛选、移除和执行队列中的每一行。

像 `copy` 这样的特殊操作由后台调度器驱动，支持暂停与恢复任务、优化传输速度并确保文件完整性。

`Move` 和 `Copy`[^copy-file] 操作会将项目分别以 `move` 和 `copy` 类型加入队列。`Paste`（`ctrl-v`）无需进入浮层即可直接执行所有排队的 `copy`、`move` 和 `symlink` 项目，将文件传输到当前活动目录。其他相关操作包括：`ExecuteQueue(selector)`、`Enqueue(kind)` 和 `ClearQueue(selector)`[^selectors]。

使用 `Queue`/`Enqueue`/`QueueBatch` 策略的菜单操作会以该操作的键名将目标加入队列。执行时，该操作的 Lua 脚本会以 `(paths, to, nav_cwd?)`[^navcwd] 参数针对每个队列项运行一次。

[^selectors]: `selector` 与 `kind` 类似，但额外支持保留字 `all`（默认）、`first`、`last` 和 `builtins`（即 `Paste` 实际上就是 `ExecuteQueue(builtins)`）。`Enqueue(kind)` 会将当前选中项以指定类型加入队列（对于自定义操作，必须满足其显示条件）。

[^navcwd]: 从导航视图执行时会传入此参数。

[^copy-file]: 此操作同时会将文件复制到系统剪贴板。

# 工具

f:st 附带了多个辅助子命令用于查询和实用功能。可通过 `fs :tool` 查看列表。

### Shell 集成

将 `fs :tool shell` 的输出通过 source 加载后，即可获得目录跳转、导航、历史文件打开以及交互式命令行编辑小部件等功能：

##### Zsh / Bash / POSIX

```sh
eval "$(fs :tool shell)"
```

##### Fish

```fish
fs :tool shell --shell=fish | source
```

##### Nushell

```nushell
# 1. 在终端中生成一次脚本：
fs :tool shell --shell=nu | save -f ~/.config/nushell/fist.nu

# 2. 添加到你的 config.nu ($nu.config-path)：
source ~/.config/nushell/fist.nu
```

---

跳转函数（`z`）是 `cd` 的替代品，区别在于它能从统一的 f:st 数据库中将不完整的查询词匹配到最可能的目标目录。此行为受 zoxide[^zoxide] 启发。

> [!NOTE]
>
> 此外，还有几种特殊查询可用于启动交互式搜索：
>
> - 唯一参数是有效路径：直接 `cd`。
> - 无参数：从历史记录中交互式选择。
> - 最后一个参数是 `.`：交互式搜索最佳匹配目录的子目录。
> - 末尾 `.`/`./` 紧邻前方如果是有效路径，则将其作为视图目标而非查询词。
> - 其他情况：`cd` 进入该搜索词的最佳匹配目录（如果存在）[^jump-nav]。
>
> 相比 zoxide 的另一项改进是引入了 `history.refind` [设置](#配置)。
> 当找不到匹配项，或排名第一的结果就是当前目录时，此设置会自动启动交互式界面。

打开函数（`Z`）为文件带来了类似的功能，可从你的文件历史记录中打开[^lessfilter_edit]匹配项（末尾加 `.` 可打开目录）。

[^lessfilter_edit]: 使用 [lessfilter 的 edit](#lessfilter) 预设。

命令行编辑小部件函数会将你选中的路径直接插入到命令行中。默认情况下，`shift-left` 绑定为递归目录搜索，`shift-right` 绑定为递归文件搜索。还有一个绑定在 `shift-down` 的全文搜索小部件：默认操作是在编辑器中打开匹配位置，但你仍然可以按 `alt-enter` 将路径插入命令行。

要禁用任何函数或小部件，只需将其按键绑定设为空字符串即可。

> [!NOTE]
>
> 这些同时也是 fzf 的默认快捷键（且功能类似），因此使用 f:st 时建议禁用 fzf 的对应绑定。
>
> 另外，在将它们添加到 Shell 启动脚本之前，你可以先直接运行输出内容来试用。在 POSIX Shell 中，只需运行 `eval "$(fs :tool shell --myshell)"`。

#### 附加选项

加上 `--aliases` 标志会在初始化时添加一些[别名定义](https://squirreljetpack.github.io/fist-docs/shell-integration#aliases-and-environment-assumptions)。

为了速度与安全性，建议通过 `--shell` 参数显式指定你实际使用的 Shell[^shell-cache]。

### Lessfilter

预览器由 lessfilter 工具控制。

lessfilter 工具会分发到 9 个预设：

- `preview`：预览视图
- `display`：终端显示
- `extended`：终端交互或详细显示
- `info`：元数据与原始信息
- `open`：系统默认打开
- `edit`：编辑
- `alternate` 和 `alternate2`：供自定义使用的额外预设

<img src=".README.assets/lessfilter-info.png" alt="info 预设，使用 mediainfo 显示图片元数据" width="666" />

图片会使用你终端支持的最佳图形协议（sixel、kitty 或 iTerm2）进行渲染，否则回退到 Unicode 半块字符。

<img src=".README.assets/image-preview.png" alt="使用 sixel 协议以像素分辨率渲染的图片预览" width="666" />

每个预设都由[配置文件](https://github.com/Squirreljetpack/fist/blob/main/assets/config/lessfilter.toml)中的规则表配置。每条规则是一个 `(Actions, Patterns)` 对；对于给定文件，系统会选择模式得分最高的规则，并对其目标文件调用对应的动作。更详细的说明见[官方文档](https://squirreljetpack.github.io/fist-docs/lessfilter)。

f:st 自带一套合理的默认配置，广泛覆盖各种文件类型；如需覆盖默认行为，只需声明想要的动作及其所需条件即可。例如：

```toml
### --- lessfilter.toml -- ###

preview = [
    # ...
    # 对于 mime-type 为 sqlite-3 的文件，且系统中安装了 sqlite3，此规则得分为 20。
    # sqlite 是一个自定义动作，其定义可在默认的 lessfilter.toml 配置文件中找到。
    [["sqlite"], ["application/vnd.sqlite3", "have:sqlite3"]],
    # ...
]

# 当调用 edit 动作时（在 `fist` 中或通过 `n` 别名），
# 属于以下类别的任何文件都将使用系统默认首选应用打开。
# 由于此规则优先级最低（最多为 1），之前的任何规则都会覆盖它。
edit = [
    [
        ["Open"],
        [
            "1|cat:document",
            "1|cat:spreadsheet",
            "1|cat:email",
            "1|cat:academic",
        ],
    ],
]
```

内置动作包括：

- `Directory`
- `Text`
- `Image`
- `Extract`
- `Metadata`
- `Open`
- `Header`
- `None`

你可以使用与 `[bind]` 下动作相同的 Shell + [模板](https://squirreljetpack.github.io/fist-docs/output-templates#the-format-template)语法来定义额外动作。例如：

```toml
[rules]
alternate = [
    [["code"], ["*/*"]],
]
[actions]
code = 'code --add {}'
```

请注意，如果缺少所需的[依赖项](#依赖项)，某些默认预览将无法显示。

如果某个文件的解析结果不符合预期，运行 `fs :tool lessfilter --diagnose <PATH>` 可以查看配置对该文件的具体解析过程和原因。

### 其他工具

fs 对外暴露了它在内部使用的几个通用实用功能：

- `diskspace`：极速并行目录树/体积列表工具，使用与主应用按大小排序相同的后台工作线程。
- `trash`：跨平台工具，用于轻松将文件移至系统回收站。
- `action`：直接运行某个菜单操作。
- `check`：验证你的配置文件。
- `types`：列出所有支持的文件类型，供 [find 子命令](#查找find)的 `-t` 参数以及 [lessfilter](#lessfilter) 的 `cat` 条件使用。
- 其余工具请运行 `fs :tool` 查看完整列表。

[^jump-nav]: 还有最后一种情况：如果最后一个参数是 `./`，`z` 会以交互方式导航最佳匹配目录。该功能也直接通过 `x` 提供（可通过 `--nav-name` 配置）。

[^shell-cache]: 另一项优化是缓存生成的初始化命令：我的 [zcomet 分支](#https://github.com/Squirreljetpack/zcomet) 支持此功能。

[^zoxide]: f:st 默认采用了一种受[该项目](https://github.com/jghub/ze/tree/master)启发而改进的实现；不过禁用 lambda 后也可以切回简单的 [zoxide](https://github.com/ajeetdsouza/zoxide) 实现：

    **事件时钟（Event clock）**：zoxide 的分数衰减与挂钟时间绑定。问题在于，经过一段较长时间不活跃后，所有分数都会衰减趋近于零，回归后最先访问的几个目录会立刻霸占榜首，无视此前的历史记录。f:st 用事件时钟取代了挂钟时间：每次 `cd` 操作使时钟前进一格。不活跃期间时钟保持静止，分数不会衰减。

    **评分机制（Scoring）**：项目按分数排序。在 zoxide 中，分数由“次数 × 近期度分段”计算。f:st 将其替换为单指数衰减核。衰减速率由 `lambda` 控制（默认为 `8e-3`，半衰期约为 87 次操作）。

    **统一数据库（Unified database）**：f:st 维护单一 SQLite 数据库，统一追踪文件、目录和应用程序。

    **自动清理（Pruning）**：一旦数据库超过一定大小，会自动以惰性方式进行清理。更多信息见 `fs :tool bump --help`。

    **交互式回退（Interactive fallback）**：当找不到匹配项，或排名第一的结果就是当前目录时，f:st 可配置为启动交互式搜索界面，而不是直接报错失败。

# 附加信息

fist 已集成到 [CommandSpace](https://github.com/Squirreljetpack/command-space) 中，你或许也会感兴趣。

### 依赖项

**必需：**

- [`fd`](https://github.com/sharkdp/fd) (`fd-find`)：递归文件搜索（[Find](#查找find) 视图）。
- [`ripgrep`](https://github.com/BurntSushi/ripgrep) (`rg`)：全文搜索（[Search](#搜索search) 视图）。

**可选：**

- [`matchmaker-cli`](https://github.com/Squirreljetpack/matchmaker) (`mm`)：用于查看预览和命令输出的分页器。
- [`bat`](https://github.com/sharkdp/bat)：带语法高亮的文本预览与显示。
- [`eza`](https://github.com/eza-community/eza)：预览和 `liza` 中的增强目录列表。
- [`mediainfo`](https://mediaarea.net/en/MediaInfo)：[lessfilter](#lessfilter) 的 `info` 预设中用于展示媒体元数据（图片、音频、视频等）。
- `sqlite3`：默认 [lessfilter](#lessfilter) 配置中用于预览 SQLite 数据库的表和行。
- [`kreuzberg`](https://github.com/kreuzberg-dev/kreuzberg)：用于提取除 PDF 和 Office 文档之外更多文档类型的通用提取器。

### 完全卸载

1. **移除二进制文件**：

   ```sh
   # 通过 cargo 安装：
   cargo uninstall fist
   # 通过安装脚本安装：
   rm -f ~/.cargo/bin/fs /usr/local/bin/fs
   ```

2. **移除 Shell 集成**：
   - **Bash / Zsh / POSIX**：从 `~/.bashrc` 或 `~/.zshrc` 中删除 `eval "$(fs :tool shell)"`。
   - **Nushell**：从 `~/.config/nushell/config.nu` 中删除 `source ~/.config/nushell/fist.nu`，并删除 `~/.config/nushell/fist.nu` 文件。
   - **Fish**：从 `~/.config/fish/config.fish` 中删除 `fs :tool shell --shell=fish | source`。

3. **移除配置、状态和缓存文件**：

   ```sh
   rm -rf ~/.config/fist ~/.local/state/fist ~/.cache/fist
   ```

### 常见问题（FAQ）

**接下来我该做什么？**

帮助文档非常丰富且触手可及：查阅[用户文档](https://squirreljetpack.github.io/fist-docs/)、在命令行使用 `--help`，或在应用内按 `alt-h`。

**f:st 崩溃了！**

很可能是结果数量过多导致的，通常只在 Find 面板启用 `follow` 时才会发生。`f:st` 不限制条目摄入量，因此可能会超出你的内存（RAM）容量。

**模糊筛选支持拼写容错吗？**

默认不支持，但有[对应的设置可以开启](https://squirreljetpack.github.io/matchmaker-docs/queries#matching-backends-and-scoring)。

**如何复制到剪贴板？**

`CopyPath` 会将文件路径复制到系统剪贴板（通过 SSH 连接时也有效）。`Copy`（`ctrl-c`）会同时将文件加入队列并复制到系统剪贴板。

### 另请参阅

- [junegunn/fzf](https://github.com/junegunn/fzf)
- [fd](https://github.com/sharkdp/fd)
- [rg](https://github.com/BurntSushi/ripgrep)

[更多内容即将推出]

### 许可证

F:st 基于 GNU Affero General Public License v3（AGPL-3.0）许可发布。详见 [LICENSE](./LICENSE)。
