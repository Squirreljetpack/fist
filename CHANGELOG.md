## [0.1.1] - 2026-12-28

### 🚀 Features

- Rework toasts for pinned and unpinned entries
- Add `history.unchecked` prefixes to skip existence checks, and allow `--glob` to filter `bump --prune`

### 🐛 Bug Fixes

- *(windows)* Escape preview executable paths, use `CONOUT$` for pager/OSC52, fall back to Notepad, and canonicalize shifted symbol binds
- *(windows)* Simplify paths with `cba::bath` and split shell/alias scripts per shell
- *(windows)* Preserve console stderr/UTF-8 in PowerShell widgets and use `minus` tty sink helpers
- *(copy)* Preserve directory times
- Drop forced frecency sort for the dirs view and redundant overlay default overrides

### ⚙️ Miscellaneous Tasks

- *(shell)* Adapt to `cba` 0.10's `SHELL: Vec<String>` API

## [0.1.0] - 2026-12-26

### 🚀 Features

- Add --follow/no-follow for find & search, --store & --watch for :custom, tighten various logic for :custom, enable --follow for file and directory shell widgets
- Rename preview menu layout labels
- Watch custom view parent directories on listing completion
- *(cli)* Add :tool dump/paths/--help, lazy clipboard, drop --config/--mm-config/--dump-config

### 🐛 Bug Fixes

- Suppress empty toast while archive extraction is in flight
- Drop atty, verbose open with o alias
- Handle bracketed paste in overlays

### 🚜 Refactor

- *(config)* Move clipboard settings into [clipboard] in config.toml

### 📚 Documentation

- Move mediainfo out of cargo install in README

## [0.0.13] - 2026-12-23

### 🚀 Features

- *(menu)* Add new pane picker overlay
- Rename app view to programs
- ShowPreview + Execute paged
- *(exec)* Support custom shell via misc.shell
- Nav.sort_numeric_by_name
- Programs double-click, switch-view parent/history gating, :mount subcommand
- *(menu)* Generalize builtins into MenuStrategy::Action and rework MenuOverlay
- Optimize menu population
- *(programs)* Toast Opening on alt-shift-open via enter_programs_view
- Remap system open to Advance when no desktop session
- *(container)* Add GitHub Codespaces image and devcontainer
- *(search)* Make ToggleFilter toggle visibility and CycleFilter cycle regex/fixed/single
- Remove :tool colors, introduce :tool links
- Replace interface.jump_or_advance with JumpOrAdvance bind
- Include gif by default
- Configurable menu styles
- LFPreview ! prefix forces header
- Add next layout row to preview menu
- Right-click prompt opens views menu when cursor enabled
- Toast cancellations

### 🐛 Bug Fixes

- Various
- Restore tty mode after foreground shell execution
- *(exec)* Restrict misc.shell to foreground commands and add misc.noninteractive_shell
- *(pager)* Log minus errors and panics instead of silently dropping them
- *(exec)* Use noninteractive_shell for ExecutionMode::Paged
- Align mm.dev preview binding comment

### 💼 Other

- Add size rule, raw action
- Set previewer.delay_clear_ms = 250

### 🧪 Testing

- Update dev configs

### ⚙️ Miscellaneous Tasks

- Publish codespaces image on release tags and serialize image builds

## [0.0.12] - 2026-12-12

### 🚀 Features

- *(lessfilter)* Session/env conditions
- Pager.toml config for the built-in pager
- Result selection in menu
- Sunset prompt lock

### 💼 Other

- Update to latest and relax version floors
- Load repeated action names and split the loader out of mod
- Ctrl-s toggles default/all visibility
- Rename lock_prompt_on_click to focus_cwd_on_click
- Handle desktop-only handlers without a session

### 🚜 Refactor

- *(mount)* Share image-extension predicate across backends
- *(container)* Real demo files

## [0.0.11] - 2026-12-06

### 🚀 Features

- *(container)* Bundle `GETTING_STARTED.md` and starter actions in the image

### 🐛 Bug Fixes

- *(lessfilter)* Detect text with the pager's `is_text_file`, and match PDF after `!type:text`

### 🚜 Refactoring

- *(fd)* Resolve `fdfind` and `fd` through `has_any`

## [0.0.10] - 2026-12-06

### 🚀 Features

- *(log)* Append the spawned-command log and rotate it at `misc.max_log_size`
- *(execute)* `ExecutePrompt` on `alt-x` runs a shell command in the current directory; queue, options, preview and copy-path keys are reassigned
- Container image with preview tools, demo tree and shell integration
- *(lessfilter)* `extract_mode` and preset-aware `Extract` for PDF and Office documents

### 🐛 Bug Fixes

- *(spawn)* Always detach the default opener and log detached stderr
- *(spawn,log)* Truncate append-mode logs in place and inherit stderr under `-v`

### 🚜 Refactor

- Rename the persistent stash from `bookmark` to `bookmarks`

### 🧪 Testing

- Trim tests

## [0.0.9] - 2026-12-05

### 🚀 Features

- *(app)* alt-return to spawn, feed the selection to the App pane bind, bound to alt-shift-o
- Video thumbnails (+ trim lessfilter strats)
- Custom menu alias overrides
- Git (v1) + lua gates
- Add Windows win.lessfilter.toml and bundle on windows

### 🐛 Bug Fixes

- Vis.follow by default, exclude ~/Library by default
- Menu action strict ordering

### 📚 Documentation

- Cleanup

### ⚙️ Miscellaneous Tasks

- Change workflow triggers

### 💼 Other

- Target the cwd only while the cursor is disabled

## [0.0.8] - 2026-11-30

### 🚀 Features

- Mouse support

### 🐛 Bug Fixes

- *(help)* Size help tables to the terminal width

### 🚜 Refactor

- *(queue)* Rename QueueView to QueueScope
- Rename FsPane to FsView and the panes config namespace to views

### 📚 Documentation

- Prune
- Rebrand panes to views in the README

### ⚡ Performance

- Lazy OnceLock FileData and defer Myme file probes
- Evaluate menu actions concurrently with rank ordering

## [0.0.7] - 2026-11-28

### 🚀 Features

- Remove pager tool
- Better paged previews
- Shutdown faster
- *(queue)* Toggle ShowQueue, confirm accepts while transfers run
- *(queue)* Per-row item options overlay
- *(mount)* Use zbus UDisks2 D-Bus API on Linux
- *(actions)* swap, organize: normalize filename
- *(queue)* Patch selection style over current row, error toast for optionless rows
- *(lua)* Bare and context-prefixed toast forms
- Improve toasts
- Alt-open in app pane

### 🐛 Bug Fixes

- *(execute)* Decode silent-mode discriminants correctly
- *(clipboard)* Silent copies log failures instead of toasting
- Preserve prompt-cursor through reload
- Blocking fs ops in render
- Skipped re-renders
- *(mount)* Detect hotplug-bus and dm-backed external volumes
- *(help)* Unify help discriminants in ExecutionMode
- *(reload)* Repopulate on an empty Reload action
- *(reload)* Drop the stale results table when entering a directory
- *(menu)* Pasted newlines no longer submit the prompt
- *(db)* Keep fist temp paths out of history
- *(menu)* Show Extract for supported selections
- Keep blocking fs work off the UI thread and the queue lock
- Various

### 💼 Other

- Clearer destructive confirm labels
- matchmaker 0.2.0

### 🚜 Refactor

- *(render)* Carry the render cwd in the picker's column context
- *(results)* Delay_clear_ms bounds the reload hold

### 📚 Documentation

- Update

### ⚡ Performance

- *(fist-size)* Classify added paths on the pool, not the caller
- Load menu actions on first menu open

## [0.0.6] - 2026-11-20

### 🐛 Bug Fixes

- Compile on targets without a SIMD kernel (wasm), and keep the icon path off when no image feature is enabled
- *(ci)* Publish to npm on tag releases; a called workflow sees the caller's `push` event, so the old `workflow_call` gate skipped every publish

### 💼 Other

- *(dist)* Ship an `aarch64-unknown-linux-musl` build

## [0.0.5] - 2026-11-20

A broad release focused on configurability, navigation, and day-to-day polish.

- Menus, actions, and bindings are now configurable, with pane-scoped modes, multiselect batch actions, Lua action modules, and confirm/wait execution modes.
- The pager gained follow mode, goto, copy-on-select, and mouse scrolling, with better handling of piped input.
- Stashes, history, and jump behavior were reworked: configurable stash panes, history exclusions, the `Z` history jump, and `JumpOrAccept`.
- Shell integration now covers more shells, with safer init scripts and prompt redraws.
- Added mount v1, system clipboard copy, native lessfilter image previews, and richer find/search panes.
- Archive extraction is now contained against path and symlink escapes, and Windows file opening and quoting were fixed.
- Rendering, watchers, queueing, and the copy/move workers received performance and stability work.
- CI now covers Linux and macOS alongside Windows, and packaging metadata and install docs were refreshed.

## [0.0.4] - 2026-08-19

### 🚀 Features

- Alt-accept cli flag
- Robust cwd, jump rework, and fullscreen modes
- Smart autovisibility, autorefresh, and trash improvements
- Tools log, NewDir, and state restoration
- Keybinding improvements, zoxide scoring, and trash tool
- Stash database and stash panes
- Wildcard file rules
- Menu_action scaffolding
- Menu actions in the overlay and queue renames
- App overlay
- Live overlay state and paged lua execution
- Db-backed deletes and apps-pane improvements
- Unzip and log fixes
- Custom type groups and :tool ds
- Isolated lua VMs for menu actions
- Ds multi-input tree flags
- Rename cut to move
- Pager
- Docs
- Improve toasts
- Pager cb

### 🐛 Bug Fixes

- Paste panic and queue overlay deadlock
- Walker .git ignore and final fixes
- Various

### 🚜 Refactor

- Stash rework and mimalloc allocator
- PathItem and :custom stream redesign
- Stash state and dispatch by kind
- Apps pane and operation queue
- Per-stash settings and transient stashes

### 📚 Documentation

- Update README

## [0.0.3] - 2026-03-11

### 🚀 Features

- Adjust shell defaults
- Shell fixes + begin support shell completions
- Rework lessfilter metadata processing
- Add some hueristics to fd cmd builder (smart hidden and no_ext) for more convenient cli usage
- Use joinset to for safer shutdown with long-running tasks.
- Score weighting
- Zsh keybinds
- Display-batch + code cleanup
- Preview line highlight
- Support cli fullscreen flag
- Open_with menu action
- --style=icon-colors, --enter-prompt
- Resolve_symlinks and query_strategy options in HistoryConfig
- ConfirmOverlay

### 🐛 Bug Fixes

- Retained piping for FsAction::Display

### 💼 Other

- Update deps

### 🚜 Refactor

- Migrate from Effect to direct action handling
- Remove wrapper types in actions + fixes

### 🎨 Styling

- Lints

## [0.0.2] - 2026-01-14

- Support actions parsing
- make spawn_with configurable
- fix stash queue
- various fixes and improvements

## [0.0.1] - 2026-01-05

Initial release
