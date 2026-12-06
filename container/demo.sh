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

This tree is disposable. Poking at it (renaming, copying, trashing) only
changes this run's copy.

Things worth trying:

- type into the query bar: `pdf`, `png`, `video`, `sql`, `readme`
- the preview pane is always open; `alt-i` shows file metadata
- `f1` for the in-app help, `alt-e` for the context menu
- `ctrl-q` for the queue, `ctrl-o` for options, `alt-x` to run a shell command
- `ctrl-esc` opens an interactive bash shell preconfigured with `z`, `x`, `Z`, `l`, `la`, `ll`, and Shift+Arrow widgets
- `fs :help` lists the CLI

Files here cover the preview paths: PDF, DOCX, images, video, audio, archives,
source code, CSV, JSON, SQLite and a git work tree.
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
