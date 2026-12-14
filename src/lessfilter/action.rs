use std::ffi::OsString;
use std::path::{Path, PathBuf};

use arrayvec::ArrayVec;
use cba::broc::has;
use cba::vec_;
use serde::{Deserialize, Deserializer};

use crate::arr;
use crate::cli::paths::current_exe;
use crate::lessfilter::Preset;
use crate::lessfilter::helpers::{fs_paged, infer_editor, infer_visual};
use crate::lessfilter::thumbnail::is_previewable_image;

#[derive(
    Debug, Hash, PartialEq, Eq, Clone, serde::Serialize, strum::Display, strum::EnumString,
)]
#[serde(untagged)]
pub enum Action {
    // core
    Directory,
    Text,
    /// Page the file's bytes as they are: no highlighting, markdown, or image
    /// dispatch (a `cat` that pages itself when stdout is a terminal).
    Raw,
    Image,
    Extract,
    Metadata,

    Open, // always system open
    Header,
    None,
    // todo: Url,
    /// Key to a custom [action](super::config::CustomActions). Any id that
    /// matches no builtin keeps the id as its payload.
    #[strum(default)]
    #[strum(to_string = "{0}")]
    Custom(String),
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;

        Ok(Action::from(s.as_str()))
    }
}

/// One renderable step for a file: either an in-process display (header,
/// metadata, pager) or a program to spawn with args.
///
/// A `Vec<OsString>` command line converts into a [`Prog`](CommandStrategy::Prog)
/// wrap (first element = program, rest = args); an empty line becomes
/// [`None`](CommandStrategy::None).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandStrategy {
    /// Page [PathBuf] with `mm pager`, falling back to the in-process minus
    /// pager when `mm` is not on `PATH` and `interactive` is false.
    ///
    /// `interactive = false` sets `PG_IMAGE=false`; `interactive = true` sets
    /// `PG_INTERACTIVE=true` so `mm pager` renders images and markdown natively.
    Pager { path: PathBuf, interactive: bool },
    /// Extract document content from [PathBuf] according to the preset's
    /// configured [`ExtractMode`](super::config::ExtractMode).
    ///
    /// When `framed` is true, prints the path `Header` before extracted
    /// content and `Metadata` after — only if extraction succeeds.
    Extract {
        path: PathBuf,
        interactive: bool,
        framed: bool,
    },
    /// Display [PathBuf] as an image (or resolve a native thumbnail if it is not
    /// directly decodable), or print single-line metadata when `FS_PAGED=true`.
    Image(PathBuf, Option<String>),
    /// Show the app header in-process.
    Header,
    /// Write [PathBuf]'s bytes verbatim: paged by the in-process minus pager
    /// when stdout is a terminal, streamed straight through otherwise.
    Raw(PathBuf),
    /// Show metadata for [PathBuf] in-process.
    Metadata(PathBuf),
    /// Show an error message and wait for keypress in-process.
    ShowError(String),
    /// Open the handled paths with the system opener in-process.
    SystemOpen,
    /// Spawn the given program with args.
    Prog(OsString, Vec<OsString>),
    /// No program to spawn (empty command line).
    None,
}

impl CommandStrategy {
    pub fn pager(path: impl Into<PathBuf>) -> Self {
        Self::Pager {
            path: path.into(),
            interactive: false,
        }
    }

    pub fn interactive_pager(path: impl Into<PathBuf>) -> Self {
        Self::Pager {
            path: path.into(),
            interactive: true,
        }
    }
}

/// Wrap a complete command line (program + args) into a spawn strategy; an
/// empty line becomes [`None`](CommandStrategy::None).
impl From<Vec<OsString>> for CommandStrategy {
    fn from(line: Vec<OsString>) -> Self {
        let mut it = line.into_iter();
        match it.next() {
            Some(prog) => CommandStrategy::Prog(prog, it.collect()),
            None => CommandStrategy::None,
        }
    }
}

#[allow(warnings)]
impl Action {
    pub fn to_progs(
        &self,
        path: &Path,
        preset: Preset,
    ) -> (ArrayVec<CommandStrategy, 5>, [bool; 3]) {
        self.to_progs_for(path, preset, fs_paged(), has("mm"))
    }

    pub(crate) fn to_progs_for(
        &self,
        path: &Path,
        preset: Preset,
        paged: bool,
        has_mm: bool,
    ) -> (ArrayVec<CommandStrategy, 5>, [bool; 3]) {
        use CommandStrategy::{Header, Metadata, Prog, ShowError, SystemOpen};

        match preset {
            Preset::Default => return Default::default(), // do nothing, should be unreachable
            Preset::Open | Preset::Alternate | Preset::Alternate2 => {
                // standard actions in these presets are just open
                if matches!(
                    self,
                    Action::Directory
                        | Action::Text
                        | Action::Raw
                        | Action::Image
                        | Action::Extract
                        | Action::Metadata
                ) {
                    return (arr![SystemOpen], [true, false, false]);
                }
            }
            _ => {}
        };

        match self {
            Action::Directory => match preset {
                Preset::Preview => (
                    arr![Prog(
                        current_exe().into(),
                        vec_![: ":tool", "liza", ":u2", "--", path]
                    )],
                    [true, false, true], // read + execute
                ),
                Preset::Display => (
                    arr![Prog(
                        current_exe().into(),
                        vec_![: ":tool", "liza", ":u", "--", path]
                    )],
                    [true, false, true],
                ),
                Preset::Extended => (
                    arr![Prog(
                        current_exe().into(),
                        vec_![: ":tool", "liza", "::nav", ":a", "--", path]
                    )],
                    [true, false, true],
                ),
                Preset::Info => (
                    arr![Prog(
                        current_exe().into(),
                        vec_![: ":tool", "liza", ":sba", "--", path]
                    )],
                    [true, false, true],
                ),
                Preset::Edit => (arr![infer_visual(path)], [true, false, true]),
                Preset::Default | Preset::Open | Preset::Alternate | Preset::Alternate2 => {
                    unreachable!()
                }
            },
            Action::Text => match preset {
                Preset::Preview | Preset::Display => {
                    (arr![CommandStrategy::pager(path)], [true, false, false])
                }
                // bat has a "native" header but using our app header is more consistent
                Preset::Extended => {
                    if paged && has_mm {
                        (
                            arr![CommandStrategy::interactive_pager(path)],
                            [true, false, false],
                        )
                    } else {
                        (
                            arr![Header, CommandStrategy::pager(path), Metadata(path.into())],
                            [true, false, false],
                        )
                    }
                }
                Preset::Info => (
                    arr![
                        Prog(
                            current_exe().into(),
                            vec_![: ":tool", "liza", ":l", "--", path]
                        ),
                        Metadata(path.into())
                    ],
                    [true, false, false],
                ),
                Preset::Edit => (arr![infer_editor(path)], [true, true, false]),

                Preset::Default | Preset::Open | Preset::Alternate | Preset::Alternate2 => {
                    unreachable!()
                }
            },
            Action::Image => match preset {
                Preset::Preview | Preset::Display => (
                    arr![CommandStrategy::Image(path.to_path_buf(), None)],
                    [true, false, false],
                ),
                Preset::Extended => {
                    if paged && has_mm && is_previewable_image(path) {
                        (
                            arr![CommandStrategy::interactive_pager(path)],
                            [true, false, false],
                        )
                    } else {
                        (
                            arr![
                                Header,
                                CommandStrategy::Image(path.to_path_buf(), None),
                                Metadata(path.into())
                            ],
                            [true, false, false],
                        )
                    }
                }
                Preset::Info => (arr![Header, Metadata(path.into())], [true, false, false]),
                Preset::Edit => (arr![SystemOpen], [true, false, false]),
                Preset::Default | Preset::Open | Preset::Alternate | Preset::Alternate2 => {
                    unreachable!()
                }
            },

            // this action is basically just metadata except for extended
            // where we show stats (+ metadata if file)
            Action::Metadata => match preset {
                Preset::Extended | Preset::Info => {
                    // show file stats in addition to metadata like Info
                    let main = Prog(
                        current_exe().into(),
                        vec_![: ":tool", "liza", ":l", "--", path],
                    );
                    (
                        if path.is_file() {
                            arr![main, Metadata(path.into())]
                        } else {
                            // not a file => skip the metadata
                            // altho metadata = stats if !file, that's just a coincidence and semantically it only makes sense to show stats
                            arr![main]
                        },
                        [true, false, true],
                    )
                }
                Preset::Edit => (
                    arr![ShowError("No handler configured.".to_string())],
                    [false, false, false],
                ),
                _ => (arr![Metadata(path.into())], [true, false, true]),
            },

            Action::Open => (arr![SystemOpen], [false, false, false]),
            Action::Header => (arr![Header], [true, false, false]),
            Action::Raw => match preset {
                Preset::Edit => (arr![infer_editor(path)], [true, true, false]),
                Preset::Default | Preset::Open | Preset::Alternate | Preset::Alternate2 => {
                    unreachable!()
                }
                _ => (
                    arr![CommandStrategy::Raw(path.to_path_buf())],
                    [true, false, false],
                ),
            },
            Action::Custom(_) => unreachable!(),
            Action::Extract => match preset {
                Preset::Preview | Preset::Display => (
                    arr![CommandStrategy::Extract {
                        path: path.to_path_buf(),
                        interactive: false,
                        framed: false,
                    }],
                    [true, false, false],
                ),
                Preset::Extended => {
                    if paged && has_mm {
                        (
                            arr![CommandStrategy::Extract {
                                path: path.to_path_buf(),
                                interactive: true,
                                framed: false,
                            }],
                            [true, false, false],
                        )
                    } else {
                        (
                            arr![CommandStrategy::Extract {
                                path: path.to_path_buf(),
                                interactive: false,
                                framed: true,
                            }],
                            [true, false, false],
                        )
                    }
                }
                Preset::Info => (
                    arr![
                        Prog(
                            current_exe().into(),
                            vec_![: ":tool", "liza", ":l", "--", path]
                        ),
                        Metadata(path.into())
                    ],
                    [true, false, false],
                ),
                Preset::Edit => (arr![SystemOpen], [true, false, false]),
                Preset::Default | Preset::Open | Preset::Alternate | Preset::Alternate2 => {
                    unreachable!()
                }
            },
            Action::None => (arr![], [false, false, false]),
        }
    }

    /// submit to [matchmaker::preview::previewer::Previewer]
    pub fn to_script(
        &self,
        target: &Path,
        preset: Preset,
    ) -> String {
        if let Some(p) = target.to_str() {
            match self {
                Action::Custom(s) => s.replace("'$target'", &format!("'{}'", p)),
                _ => todo!(),
            }
        } else {
            String::new()
        }
    }
}
