opening files really needs to surface their errors somehow
but the error code/stderr is not dependable/gives false positives? we should toast/block by default.

# Bugs

drag into nav pane: ask copy or move.
drag file to system

render path relies on bat's exit status instead of file existance checks since it makes sense to also fail unreadable paths, however this incorrectly fails early exits from the pager.

editing a completed/err task resets it to pending (is this always intuitive/desirable?)

# Cursor

Back does not restore to correct position when sort is active
changing filters resets cursor
New File/Dir: Try put cursor on created
(size) resort: Track item / keep at initial
per-pane preview command for cwd focus (default none) maybe

ripgrep parsing err:
The Characters of

# Config

Configurable ignore which applies unless visibility.all for nav pane
vendor fd/rg

# lowpri

smarter determination for when to clear the dirsizecache: not too often so that entering + return doesn't need to recompute say ~, and also not too aggresive so that invalidation occurs at a sensible time

# Categories

Unify classifiers

# zoxide

exponential params arguably need tuning
score based over filter based
dont hang on network

# Full asynchronicity

zoxide
unarchive sniffing
