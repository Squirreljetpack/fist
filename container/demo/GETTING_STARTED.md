# Getting started

Start typing and the list filters as you go.

- `Up` and `Down` move the cursor.
- `Right` steps into the selected item: a directory, an archive, or a file, which opens in your editor.
- `Left` goes back to the parent directory.
- `Tab` selects an item, so later actions apply to everything you've selected.

> [!NOTE]
> `Enter` opens an item with the system default app. The container has no desktop, so use `Right` here.

## Things to try

**Preview files.** The preview pane sits beside the list. Press `?` to toggle it, `alt-i` to switch to file metadata, and `ctrl-p` to maximize it. `alt-p` opens an extended preview where one is available. Scroll with mouse, or with `shift-up` and `shift-down`.

**Look inside different formats.** Open `docs/`, `data/`, and `media/` and move over the files.

**Browse archives.** In `archives/`, press `Right` on `notes.zip` to step inside, and `Left` to come back out. Archives behave like folders.

**Find files anywhere.** Typing filters the current folder. Press `ctrl-f` to search the whole tree instead; try `mp4` or `sql`.

**Search file contents.** Press `ctrl-r` and type `Markdown`. Press `Right` on a match to open it at that line, then `ctrl-z` to return to where you were. `alt-z` moves forward again.

**Sort and filter.** Press `ctrl-o` to open the options overlay. `ctrl-s` & `ctrl-d` are view dependent shortcuts that cycle between common configurations.

**Compare two files.** Select two files with `Tab` and press `alt-e` to open the context menu. It lists only the actions that make sense for your selection, such as `diff` and `compare`. Press `F1` in the menu for a description of each.

**Copy files with the queue.** Select a file and press `ctrl-c`, move to `empty/`, and press `ctrl-v` to paste. Press `ctrl-q` to see pending operations, where you can adjust destinations and options before running them.

**Revisit places.** `ctrl-g` lists the folders and files you've visited, most relevant first. `alt-s` opens a temporary stash for collecting files, and `alt-b` shows your bookmarks.

**Spot git changes.** In `projects/demo-repo/`, `todo.txt` is marked as modified.

**Use your shell.** `ctrl-esc` drops you into bash at the current directory, with f:st's shell integration loaded. Try `z` to jump to a frequently used directory, `x` to navigate interactively, `Z` to reopen a recent file, and `l` to preview a file. Type `exit`, or run `fs`, to return.

## Keys to remember

| Keys                       | Action                                        |
| -------------------------- | --------------------------------------------- |
| `F1` / `alt-h`             | Help for the current view                     |
| `Left` / `Right`           | Go to parent / step in                        |
| `Tab`                      | Select                                        |
| `ctrl-f` / `ctrl-r`        | Find files / search contents                  |
| `ctrl-g`                   | History                                       |
| `ctrl-z` / `alt-z`         | Go back / forward                             |
| `alt-e`                    | Context menu                                  |
| `ctrl-x` / `ctrl-c` / `ctrl-v` | Cut, copy, paste                          |
| `ctrl-q`                   | Queue                                         |
| `f2`                       | Rename                                        |
| `delete`                   | Move to trash                                 |
| `alt-x`                    | Run a shell command                           |

## Two ideas worth knowing

**One list, many views.** The directory view (`Nav`), `Find`, `Search`, `History`, `Stash`, and custom views all share one interface, so selection, previews, the context menu, and the queue work identically in each. Every change of view is pushed onto a stack, which is why `ctrl-z` can always take you back.

**Prompt locking.** In `Nav`, `Left` and `Right` navigate, while `shift-left` and `shift-right` move the text cursor in the query. In `Find` and `Search`, or after pressing `Up` into the prompt, the query bar is locked, shown by a red underline, and the two pairs swap roles so you can edit your query naturally. `ctrl-space` toggles the lock at any time.

## Next steps

- [Documentation](https://squirreljetpack.github.io/fist-docs/)
- [Navigation and prompt locking](https://squirreljetpack.github.io/fist-docs/navigation-in-depth)
- [Menu actions and the Lua API](https://squirreljetpack.github.io/fist-docs/menu-actions)
- [Shell integration](https://squirreljetpack.github.io/fist-docs/shell-integration)
