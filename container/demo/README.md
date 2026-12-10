# Welcome to f:st

f:st is a terminal file manager built around a single list. That list might be a directory, search results, or your recent files, and you work with it the same way each time.

You're inside a disposable copy of the demo tree (`~/demo`). Move, rename, and delete anything you like; nothing affects the outside world.

## Where to begin

Select `GETTING_STARTED.md` and press `ctrl-p` to read it in the pager. It walks through the essentials using the files in this tree. At any point, `F1` (or `alt-h`) shows help for whatever is on screen.

## What's here

| Folder                | Good for trying                                 |
| --------------------- | ----------------------------------------------- |
| `docs/`               | PDF and DOCX previews                           |
| `data/`               | CSV, JSON, and SQLite previews                  |
| `media/`              | Image, audio, and video metadata                |
| `archives/`           | `zip` and `tar.gz` files you can browse into    |
| `projects/demo-repo/` | A git repository with an uncommitted change     |
| `notes/`              | File names with spaces and non-ASCII characters |
| `code/`               | Syntax-highlighted source files                 |
| `empty/`              | An empty folder to paste into                   |

## Limitations of the container

- **No desktop session.** `Enter` opens files with the system default app, which doesn't exist here. Use `Right` to step into a file, or `alt-n` to edit it.
- **Few menu actions.** Only `chmod +x`, `swap`, `diff`, and `compare` are installed. The rest are available in [`assets/actions/`](https://github.com/Squirreljetpack/fist/tree/main/assets/actions).
- **No mounts.** Obviously no volume or remote mounts were included in the container system. The Mounts (Show Mounts) view still shows extractions if present.
- **No video thumbnails.** They're left out to keep the image small, so `media/clip.mp4` shows metadata instead. Pull the `:full` tag, or build with `--build-arg WITH_FFMPEG=1`, to enable them.

## Learn more

- [Documentation](https://squirreljetpack.github.io/fist-docs/)
- [Source and installation instructions](https://github.com/Squirreljetpack/fist)
