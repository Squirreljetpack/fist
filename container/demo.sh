#!/bin/sh
# Builds the disposable sandbox shown by `podman run --rm -it fist`.
# Everything is generated at build time; nothing is downloaded.
set -eu

root=${1:-/opt/fist/demo}
rm -rf "$root"
mkdir -p \
    "$root/empty" \
    "$root/notes/archive" \
    "$root/code" \
    "$root/data" \
    "$root/docs" \
    "$root/media" \
    "$root/archives" \
    "$root/projects"

cat > "$root/README.md" <<'EOF'
# f:st demo sandbox

This tree is temporary. See `GETTING_STARTED.md`.

Things worth trying:

- type into the query bar: `pdf`, `png`, `video`, `sql`, `readme`
- the preview pane: `alt-i` shows file metadata
- `F1` or `alt-h` for in-app help, `alt-e` for the context menu (select two files with `Tab` to try `diff`, `compare`, or `swap`. `F1` in the menu describes the actions.)
- `ctrl-q` for the queue, `ctrl-o` for options, `alt-x` to run a shell command.
- `ctrl-esc` opens an interactive bash shell preconfigured with `z`, `x`, `Z`, `l`, `la`, `ll`, and Shift+Arrow widgets. Type `exit` or `fs` to return / re-enter `f:st`.

## Container limitations

- **Menu actions:** Only a minimal set is preinstalled (`chmod +x`, `swap`, `diff`, `compare` in `~/.config/fist/`). More official actions (compression, git, organization, conversion, sharing) live in [`assets/actions/`](https://github.com/Squirreljetpack/fist/tree/main/assets/actions).
- **Video thumbnails:** Omitted from the default image to stay small (`media/clip.mp4` falls back to metadata; build with `--build-arg WITH_FFMPEG=1` or pull `:full` to enable them).
- **No desktop session:** System open (`Enter` / `xdg-open`) has no GUI environment here; step into text files with `Right` or `alt-n` (`nano`), and inspect other files via the preview pane or `alt-i`.
- **Archive formats:** You can step into `zip`, `7z`, `tar.gz`, `tar.xz` with `Right` as well.
EOF

cat > "$root/GETTING_STARTED.md" <<'EOF'
# Getting started with f:st

`f:st` displays the filesystem through different view types such as directories, recursive search, full-text search, history, and stashes. Press `ctrl-p` to read this file in the pager, or `F1` / `alt-h` anytime for context-aware keybind help.

## Keybindings

### Navigation & opening

- `Up` / `Down`: Move cursor (`Up` at the first row enters the prompt).
- `Left` / `Right`: Parent / Advance (enter directories and archives, edit text files, open images).
- `Enter`: Default system open (`Alt-Enter`: print path; `Ctrl-Enter` / `alt-o`: lessfilter open; `alt-n`: edit).
- `Tab`: Toggle selection (`ctrl-a`: cycle select all; `ctrl-shift-a`: clear selections).

### Panes & history

- `ctrl-f` / `ctrl-r`: Recursive file find / Full-text search (`ctrl-r` toggles query vs filter mode).
- `ctrl-g`: History pane (visited folders and files).
- `alt-s` / `alt-b`: Transient stash / Bookmarks stash.
- `ctrl-z` / `alt-z`: Undo / Redo pane history.

### File actions & overlays

- `ctrl-x` / `ctrl-c` / `ctrl-v`: Queue move, queue copy, paste.
- `f2` (`ctrl-shift-r`): Rename · `ctrl-n` / `ctrl-shift-n`: New file / folder.
- `delete` (`ctrl-backspace`) / `shift-delete`: Trash / Delete permanently.
- `alt-e` (`ctrl-e`): Context menu · `ctrl-q`: Queue · `ctrl-o` (`ctrl-,`): Pane options.
- `alt-c` (`ctrl-shift-c`): Copy path · `alt-shift-o`: Choose app to open with.
- `ctrl-s`: Toggle hidden/ignored · `ctrl-d`: Cycle filter.
- `alt-x`: Run a shell command · `ctrl-esc`: Drop into `$SHELL` at the current directory.

### Previews & prompt

- `?`: Toggle preview · `alt-i` (`alt-/`): Toggle metadata/info preview.
- `ctrl-p` / `alt-p`: Maximize preview / extended preview (`shift-up` / `shift-down`: scroll preview).
- `ctrl-space` (`alt-hyphen`): Toggle prompt lock.
- `ctrl-1`..`ctrl-9` / `alt-space`: Jump or accept.

> You mostly only need the first two sections to get moving; every overlay also has its own `alt-h` help screen.

## Core concepts

- **Panes:** `Nav` (directory), `Find` (`ctrl-f`), `Search` (`ctrl-r`), `History` (`ctrl-g`), `Stash` (`alt-s`), and `:custom` streams all share the same selection, preview, menu, and queue mechanics.
- **Prompt locking:** In `Nav`, `Left`/`Right` step out of and into directories while `Shift+Left`/`Right` moves the text caret. Entering query-driven panes (`Find`, `Search`) or pressing `Up` into the prompt locks the query bar (red underline) so `Left`/`Right` move the caret instead (`ctrl-space` toggles manually).
- **Dispatcher (`lessfilter`):** Previews, `Right` (`Advance`), `alt-i` (`Info`), and `alt-p` (`Extended`) score file rules in `lessfilter.toml` (MIME type, category, extension, git state, installed tools) so one key does the right thing per filetype.
- **Context menu & queue:** `alt-e` shows only actions whose conditions match your current selection (`actions.toml` and `actions/*.toml`, scripted in Lua). Transfers (`ctrl-c`, `ctrl-x`) and queued actions stage into `ctrl-q` where destinations and options can be edited before execution (`ctrl-v` runs queued copies/moves immediately).
- **Shell integration:** `eval "$(fs :tool shell)"` adds frecency directory jump (`z`), interactive nav (`x`), recent-file open (`Z`), preview aliases (`l`, `la`, `ll`), and `Shift+Arrow` command-line widgets.

## Links

- **README & repository:** https://github.com/Squirreljetpack/fist
- **Documentation:** https://squirreljetpack.github.io/fist-docs/
  - Getting started: https://squirreljetpack.github.io/fist-docs/getting-started
  - Navigation & prompt locking: https://squirreljetpack.github.io/fist-docs/navigation-in-depth
  - Menu actions & Lua API: https://squirreljetpack.github.io/fist-docs/menu-actions
  - Queue: https://squirreljetpack.github.io/fist-docs/queue
  - Lessfilter & previews: https://squirreljetpack.github.io/fist-docs/lessfilter
  - Configuration (`config.toml`, `mm.toml`): https://squirreljetpack.github.io/fist-docs/configuration
  - Shell integration: https://squirreljetpack.github.io/fist-docs/shell-integration
EOF

# ---- notes: awkward names, hidden files, symlinks -------------------------
printf 'Spaces, unicode and a hidden sibling all live in this folder.\n' \
    > "$root/notes/with space.txt"
printf '日本語のメモ。検索バーで「日本語」と入力してみてください。\n' \
    > "$root/notes/日本語 メモ.txt"
printf 'Hidden files only show up with a leading-dot query or by toggling.\n' \
    > "$root/notes/.hidden"
printf 'An older note, nested one level deeper.\n' \
    > "$root/notes/archive/old.txt"
ln -s ../README.md "$root/notes/readme-link.md"

# ---- code: text previews, syntax highlighting -----------------------------
cat > "$root/code/main.rs" <<'EOF'
fn main() {
    println!("hello from the f:st demo");
}
EOF

cat > "$root/code/app.py" <<'EOF'
from dataclasses import dataclass


@dataclass
class File:
    name: str
    size: int


def biggest(files: list[File]) -> File:
    return max(files, key=lambda f: f.size)
EOF

cat > "$root/code/notes.md" <<'EOF'
# Notes

Markdown renders in the preview pane when `mm` is installed.
EOF

cat > "$root/code/index.html" <<'EOF'
<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <title>f:st demo</title>
  </head>
  <body>
    <h1>Syntax-highlighted HTML in the preview pane</h1>
  </body>
</html>
EOF

# ---- docs: built-in PDF and DOCX text extraction --------------------------
awk 'BEGIN {
    out = sprintf("%%PDF-1.4\n%%%c%c%c%c\n", 226, 227, 207, 211)
    obj[1] = "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n"
    obj[2] = "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n"
    obj[3] = "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n"
    stream = "BT /F1 16 Tf 72 720 Td (f:st built-in PDF preview) Tj 0 -24 Td /F1 12 Tf (Extracted in-process by pdf_oxide without external tools.) Tj ET"
    obj[4] = sprintf("4 0 obj\n<< /Length %d >>\nstream\n%s\nendstream\nendobj\n", length(stream), stream)
    obj[5] = "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n"
    for (i = 1; i <= 5; i++) {
        off[i] = length(out)
        out = out obj[i]
    }
    xref = length(out)
    out = out "xref\n0 6\n0000000000 65535 f \n"
    for (i = 1; i <= 5; i++) {
        out = out sprintf("%010d 00000 n \n", off[i])
    }
    out = out sprintf("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n", xref)
    printf "%s", out
}' > "$root/docs/guide.pdf"

docx_tmp=$(mktemp -d)
mkdir -p "$docx_tmp/_rels" "$docx_tmp/word"
cat > "$docx_tmp/[Content_Types].xml" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>
EOF
cat > "$docx_tmp/_rels/.rels" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>
EOF
cat > "$docx_tmp/word/document.xml" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>f:st built-in Office preview</w:t></w:r></w:p>
    <w:p><w:r><w:t>Extracted in-process by office_oxide without external tools.</w:t></w:r></w:p>
  </w:body>
</w:document>
EOF
( cd "$docx_tmp" && zip -qr "$root/docs/notes.docx" . )
rm -rf "$docx_tmp"

# ---- data: csv, json and a sqlite database --------------------------------
cat > "$root/data/people.csv" <<'EOF'
id,name,role
1,Ada Lovelace,mathematician
2,Grace Hopper,rear admiral
3,Margaret Hamilton,software engineer
EOF

cat > "$root/data/config.json" <<'EOF'
{
  "prompt": "◷ > ",
  "preview": { "width": 60, "syntax": true },
  "views": ["find", "search", "files"]
}
EOF

sqlite3 "$root/data/demo.sqlite" <<'SQL'
CREATE TABLE people (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    role TEXT NOT NULL
);
INSERT INTO people (name, role) VALUES
    ('Ada Lovelace', 'mathematician'),
    ('Grace Hopper', 'rear admiral'),
    ('Margaret Hamilton', 'software engineer');
CREATE TABLE tools (name TEXT NOT NULL, kind TEXT NOT NULL);
INSERT INTO tools (name, kind) VALUES
    ('fd', 'search'), ('rg', 'search'), ('bat', 'preview'), ('mm', 'pager');
SQL

# ---- media: thumbnails, video previews, media metadata --------------------
ffmpeg -v error -y -f lavfi -i "testsrc2=size=960x540" -frames:v 1 \
    "$root/media/cover.png"
ffmpeg -v error -y -f lavfi -i "testsrc2=size=640x360:rate=30" -t 2 \
    -pix_fmt yuv420p "$root/media/clip.mp4"
ffmpeg -v error -y -f lavfi -i "sine=frequency=440:duration=2" \
    "$root/media/tone.mp3"

# ---- archives: looked into in-process, no external extractor needed ------
tar -czf "$root/archives/notes.tar.gz" -C "$root/notes" .
( cd "$root/notes" && zip -qr "$root/archives/notes.zip" . )

# ---- a git work tree with one uncommitted change -------------------------
repo="$root/projects/demo-repo"
mkdir -p "$repo"
git -C "$repo" init -q
git -C "$repo" config user.email demo@example.com
git -C "$repo" config user.name "f:st demo"
cat > "$repo/todo.txt" <<'EOF'
- add a screenshot
- try the context menu
EOF
printf 'Generated for the f:st container demo.\n' > "$repo/README.md"
git -C "$repo" add .
git -C "$repo" commit -qm "initial commit"
printf 'an uncommitted line, so git-aware rules and status markers appear\n' \
    >> "$repo/todo.txt"
