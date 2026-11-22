//! Item templates: `{…}` placeholders expanded against the current item, the
//! selection, or a single path. Grammar reference: `docs/TEMPLATING.md`.

use std::{
    borrow::Cow,
    path::{MAIN_SEPARATOR, Path, PathBuf},
};

use cba::bring::consume_escaped;

use crate::{
    abspath::AbsPath,
    aliases::MMState,
    cli::paths::{__cwd, __home},
    mount::MountState,
    run::item::PathItem,
};

// ----------------------------------------------------------------- HOSTS

/// Whether `item` has a live destination path that templates can pass to
/// external commands (previews, execute actions). Rows with an empty path or a
/// mount state whose destination is not live/readable have no destination.
pub(crate) fn has_dest(item: &PathItem) -> bool {
    !item.path.as_os_str().is_empty()
        && !matches!(
            item.mount_state(),
            Some(MountState::Inactive | MountState::Pending | MountState::Unresponsive)
        )
}

/// One item under a template: the data a placeholder can consume.
struct Ctx<'a> {
    /// nucleo index of the item, `None` outside a live result list.
    index: Option<u32>,
    /// The "line": the value of `{}` and the base of path slices. `None` when
    /// the item exists (e.g. for `{t}`/`{#}`) but has no live destination path.
    path: Option<Cow<'a, str>>,
    /// The tail column. `None` wherever there is no item behind the path
    /// (listing, lessfilter, prompt) and while the results cursor is disabled.
    tail: Option<Cow<'a, str>>,
}

trait Host {
    fn current(&self) -> Option<Ctx<'_>>;
    /// Selected items in selection order, falling back to the current item when
    /// nothing is selected.
    fn selection(&self) -> Vec<Ctx<'_>>;
    /// Base of `.` slices.
    fn cwd(&self) -> Cow<'_, str>;
    /// Whether path values bypass shell quoting. Argv contexts (commands that
    /// are already split into words) set this so paths reach the program
    /// verbatim.
    fn raw(&self) -> bool {
        false
    }
}

struct StateHost<'a, 'b> {
    state: &'a MMState<'b>,
    /// Overrides `{}` with the resolved execution target (a parent directory or
    /// the cwd while the cursor is disabled) while the tail still comes from
    /// the current item.
    target: Option<&'a AbsPath>,
}

impl StateHost<'_, '_> {
    fn ctx_of<'s>(
        &'s self,
        index: u32,
        item: &'s PathItem,
    ) -> Ctx<'s> {
        Ctx {
            index: Some(index),
            path: has_dest(item).then(|| item.path.to_string_lossy()),
            tail: Some(item.tail_raw()),
        }
    }
}

impl Host for StateHost<'_, '_> {
    fn current(&self) -> Option<Ctx<'_>> {
        match self.state.picker_ui.current_indexed() {
            Some((index, item)) => Some(match self.target {
                Some(target) if target.as_path() != item.path.as_path() => Ctx {
                    path: (!target.as_os_str().is_empty()).then(|| target.to_string_lossy()),
                    ..self.ctx_of(index, item)
                },
                _ => self.ctx_of(index, item),
            }),
            // cursor disabled: an execution target (the cwd) still resolves, but
            // there is no item behind it
            None => self.target.map(|target| Ctx {
                index: None,
                path: (!target.as_os_str().is_empty()).then(|| target.to_string_lossy()),
                tail: None,
            }),
        }
    }

    fn selection(&self) -> Vec<Ctx<'_>> {
        let mut out: Vec<Ctx> = self
            .state
            .picker_ui
            .selector
            .iter()
            .filter_map(|&idx| {
                let item = self.state.picker_ui.worker.get_by_idx(idx)?;
                Some(self.ctx_of(idx, item))
            })
            .collect();
        if out.is_empty() {
            out.extend(self.current());
        }
        out
    }

    fn cwd(&self) -> Cow<'_, str> {
        __cwd().to_string_lossy()
    }
}

/// Single-path host: output printing, listing, lessfilter, pager and the cwd
/// prompt. Only `{t}`/`{tail}` needs an item, so the item-less contexts (listing,
/// lessfilter, prompt) leave those literal, and `{#}` is always literal here.
struct PathHost<'a> {
    path: Cow<'a, str>,
    tail: Option<Cow<'a, str>>,
    /// Base of `.` slices.
    cwd: Cow<'a, str>,
    /// Expand path values without shell quoting (argv contexts).
    raw: bool,
}

impl Host for PathHost<'_> {
    fn current(&self) -> Option<Ctx<'_>> {
        Some(Ctx {
            index: None,
            path: (!self.path.is_empty()).then(|| Cow::Borrowed(self.path.as_ref())),
            tail: self.tail.as_ref().map(|t| Cow::Borrowed(t.as_ref())),
        })
    }

    fn selection(&self) -> Vec<Ctx<'_>> {
        self.current().into_iter().collect()
    }

    fn cwd(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.cwd.as_ref())
    }

    fn raw(&self) -> bool {
        self.raw
    }
}

// ----------------------------------------------------------------- PARSER

/// What a placeholder reads. The single delimiter picks base, operation and
/// quoting, so there are no prefixes and no combinations.
enum Body {
    /// `+`: one value per selected item, joined.
    Each(Each),
    /// A single value, from the current item.
    Value(Value),
}

/// The per-item value of a `+` spec.
enum Each {
    /// `{+}` / `{S+E}`: component window of the path.
    Window { start: i32, end: i32 },
    /// `{+t}` / `{+tail}`: the tail column.
    Tail,
    /// `{+#}`: the item index.
    Index,
}

impl Each {
    /// Only the bare multi window follows the host's default quoting.
    fn raw(
        &self,
        host_raw: bool,
    ) -> bool {
        match self {
            Each::Window { .. } => host_raw,
            Each::Tail | Each::Index => true,
        }
    }
}

/// A single value: the line, a component range, or a column.
enum Value {
    /// `{}`: the line.
    Line,
    /// `{S:E}` quoted, `{S=E}` raw.
    Slice { raw: bool, start: i32, end: i32 },
    /// `{S.E}`: component range of the current directory.
    Cwd { start: i32, end: i32 },
    /// `{S~E}`: keep the first `S` and last `E` components.
    Truncate { start: i32, end: i32 },
    /// `{t}` / `{tail}`: the tail column.
    Tail,
    /// `{#}`: the item index.
    Index,
}

impl Value {
    /// Path slices with an explicit delimiter keep its quoting; the bare line
    /// follows the host's default. Display forms and columns are always raw.
    fn raw(
        &self,
        host_raw: bool,
    ) -> bool {
        match self {
            Value::Line => host_raw,
            Value::Slice { raw, .. } => *raw,
            Value::Cwd { .. } | Value::Truncate { .. } | Value::Tail | Value::Index => true,
        }
    }
}

fn parse_spec(spec: &str) -> Option<Body> {
    match spec {
        "" => return Some(Body::Value(Value::Line)),
        "t" | "tail" => return Some(Body::Value(Value::Tail)),
        "#" => return Some(Body::Value(Value::Index)),
        _ => {}
    }

    let (start, delim, end) = split_on_first_delim(spec, [':', '=', '.', '+', '~'])?;

    Some(match delim {
        // multi: a column name on the right of the delimiter, otherwise a
        // component window of every selected path
        '+' => Body::Each(match end {
            "t" | "tail" if start.is_empty() => Each::Tail,
            "#" if start.is_empty() => Each::Index,
            _ => Each::Window {
                start: parse_int(start)?,
                end: parse_int(end)?,
            },
        }),
        ':' | '=' => Body::Value(Value::Slice {
            raw: delim == '=',
            start: parse_int(start)?,
            end: parse_int(end)?,
        }),
        '.' => Body::Value(Value::Cwd {
            start: parse_int(start)?,
            end: parse_int(end)?,
        }),
        '~' => {
            let start = parse_int(start)?;
            let end = parse_int(end)?;
            // "first N … last N components" has no negative form
            if start < 0 || end < 0 {
                return None;
            }
            Body::Value(Value::Truncate { start, end })
        }
        _ => return None,
    })
}

fn parse_int(s: &str) -> Option<i32> {
    if s.is_empty() {
        Some(0)
    } else if s.starts_with('+') {
        // `+` is the multi delimiter, never a sign
        None
    } else {
        s.parse().ok()
    }
}

/// Splits at the first occurrence of any of `delims`, returning the delimiter.
fn split_on_first_delim<const N: usize>(
    s: &str,
    delims: [char; N],
) -> Option<(&str, char, &str)> {
    let mut first: Option<(usize, char)> = None;

    for d in delims {
        if let Some(i) = s.find(d) {
            if first.is_none_or(|(j, _)| i < j) {
                first = Some((i, d));
            }
        }
    }
    let (i, d) = first?;
    Some((&s[..i], d, &s[i + d.len_utf8()..]))
}

// ----------------------------------------------------------------- RENDER

/// A path-referencing placeholder had no live destination to expand, so the
/// whole template fails and resolves to an empty string.
struct MissingDest;

fn render(
    host: &impl Host,
    template: &str,
) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            consume_escaped(&mut chars, &mut out);
            continue;
        }

        if ch != '{' {
            out.push(ch);
            continue;
        }

        let mut spec = String::new();
        let mut closed = false;
        while let Some(&c) = chars.peek() {
            if c == '}' {
                chars.next();
                closed = true;
                break;
            }
            spec.push(c);
            chars.next();
        }

        let parsed = closed.then(|| parse_spec(&spec)).flatten();
        match parsed {
            Some(body) => match render_spec(host, &body) {
                Ok(Some(value)) => out.push_str(&value),
                Ok(None) => {
                    out.push('{');
                    out.push_str(&spec);
                    if closed {
                        out.push('}');
                    }
                }
                Err(MissingDest) => return String::new(),
            },
            None => {
                // unrecognized spec: leave it literal
                out.push('{');
                out.push_str(&spec);
                if closed {
                    out.push('}');
                }
            }
        }
    }

    out
}

fn render_spec(
    host: &impl Host,
    body: &Body,
) -> Result<Option<String>, MissingDest> {
    let value = match body {
        Body::Each(each) => {
            // one value per selected item, joined. Path multi-specs (`{+}`)
            // skip selections without a destination and abort the template if
            // none remain, so callers see an empty command instead of a
            // trailing-argless invocation.
            let items: Vec<String> = host
                .selection()
                .iter()
                .filter_map(|ctx| each_text(ctx, each))
                .map(|text| quote(each.raw(host.raw()), text))
                .collect();
            if matches!(each, Each::Window { .. }) && items.is_empty() {
                return Err(MissingDest);
            }
            return Ok(Some(items.join(" ")));
        }
        Body::Value(value) => value,
    };

    if let Value::Cwd { start, end } = value {
        let text = slice_text(&host.cwd(), *start, *end);
        return Ok(Some(quote(value.raw(host.raw()), text)));
    }

    let text = match value {
        Value::Tail => match host.current() {
            Some(ctx) => match ctx.tail {
                Some(tail) => tail.as_ref().to_owned(),
                None => return Ok(None),
            },
            None => return Ok(Some(String::new())),
        },
        Value::Index => match host.current() {
            Some(ctx) => match ctx.index {
                Some(index) => index.to_string(),
                None => return Ok(None),
            },
            None => return Ok(Some(String::new())),
        },
        Value::Line => {
            let path = host.current().and_then(|ctx| ctx.path).ok_or(MissingDest)?;
            path.as_ref().to_owned()
        }
        Value::Slice { start, end, .. } => {
            let path = host.current().and_then(|ctx| ctx.path).ok_or(MissingDest)?;
            slice_text(&path, *start, *end)
        }
        Value::Truncate { start, end } => {
            let path = host.current().and_then(|ctx| ctx.path).ok_or(MissingDest)?;
            truncate_path(Path::new(path.as_ref()), *start as usize, *end as usize)
        }
        Value::Cwd { .. } => unreachable!(),
    };

    Ok(Some(quote(value.raw(host.raw()), text)))
}

fn each_text(
    ctx: &Ctx<'_>,
    each: &Each,
) -> Option<String> {
    match each {
        Each::Window { start, end } => ctx
            .path
            .as_deref()
            .map(|path| slice_text(path, *start, *end)),
        Each::Tail => ctx.tail.as_ref().map(|tail| tail.as_ref().to_owned()),
        Each::Index => ctx.index.map(|index| index.to_string()),
    }
}

/// `start..end` component window of `text`, as a path string.
fn slice_text(
    text: &str,
    start: i32,
    end: i32,
) -> String {
    slice_path(Path::new(text), start, end)
        .to_string_lossy()
        .into_owned()
}

/// Shell-quote a value using the active shell's quoting rules.
fn quote(
    raw: bool,
    value: String,
) -> String {
    if raw {
        value
    } else {
        cba::broc::shell_quote(&value).unwrap_or(value)
    }
}

fn slice_path(
    path: &Path,
    start: i32,
    end: i32,
) -> PathBuf {
    let comps: Vec<_> = path.components().collect();
    let len = comps.len() as i32;

    let norm = |i: i32| {
        if i < 0 {
            (len + i).clamp(0, len)
        } else {
            i.clamp(0, len)
        }
    };

    let s = norm(start);
    let e = if end == 0 { len } else { norm(end) };

    comps[s as usize..e as usize]
        .iter()
        .fold(PathBuf::new(), |mut p, c| {
            p.push(c.as_os_str());
            p
        })
}

fn truncate_path(
    path: &Path,
    start: usize,
    end: usize,
) -> String {
    let (first, last) = split_path_ends(path, start, end);
    if last.is_empty() {
        first
    } else {
        format!("{first}…{MAIN_SEPARATOR}{last}")
    }
}

fn split_path_ends(
    path: &Path,
    start_count: usize,
    end_count: usize,
) -> (String, String) {
    let comps: Vec<_> = path.components().collect();

    let len = comps.len();

    if start_count + end_count >= len {
        return (path.to_string_lossy().into_owned(), String::new());
    }

    let first = comps[..start_count]
        .iter()
        .collect::<PathBuf>()
        .to_string_lossy()
        .into_owned();

    let last = comps[len - end_count..]
        .iter()
        .collect::<PathBuf>()
        .to_string_lossy()
        .into_owned();

    (first, last)
}

// ----------------------------------------------------------------- PUBLIC

/// State-based template: the current item, the selection and the tail column.
pub fn format_state(
    template: &str,
    state: &MMState<'_>,
) -> String {
    render(
        &StateHost {
            state,
            target: None,
        },
        template,
    )
}

/// State-based template with `{}` resolved to an execution target that is not
/// the current item's own path (a parent directory, or the cwd while the cursor
/// is disabled).
pub fn format_state_at(
    template: &str,
    state: &MMState<'_>,
    target: &AbsPath,
) -> String {
    render(
        &StateHost {
            state,
            target: Some(target),
        },
        template,
    )
}

/// Single-item template for per-item output printing: the item is the line, so
/// `{t}`/`{tail}` resolve for every printed item, but `{#}` (results index) does
/// not exist outside a live result list and stays literal. Path values expand
/// raw; `{:}` forces shell quoting.
pub fn format_item(
    template: &str,
    item: &PathItem,
) -> String {
    render(
        &PathHost {
            path: item.path.to_string_lossy(),
            tail: Some(item.tail_raw()),
            cwd: __cwd().to_string_lossy(),
            raw: true,
        },
        template,
    )
}

/// Template the matchmaker preview seam accepts
/// ([`matchmaker::AttachmentFormatter`]'s state-aware variant).
pub fn preview_formatter(
    state: &MMState<'_>,
    template: &str,
    _repeat: Option<&dyn Fn(String)>,
) -> String {
    format_state(template, state)
}

/// Single-path template for display and argv contexts without a result list
/// (listing, output, pager). Path values expand raw; `{:}` forces shell
/// quoting.
pub fn format_path(
    template: &str,
    path: &AbsPath,
) -> String {
    render(
        &PathHost {
            path: path.to_string_lossy(),
            tail: None,
            cwd: __cwd().to_string_lossy(),
            raw: true,
        },
        template,
    )
}

/// Single-path template for shell commands (lessfilter actions). Path values
/// are shell-quoted by default; `{=}` forces raw.
pub fn format_path_shell(
    template: &str,
    path: &AbsPath,
) -> String {
    render(
        &PathHost {
            path: path.to_string_lossy(),
            tail: None,
            cwd: __cwd().to_string_lossy(),
            raw: false,
        },
        template,
    )
}

/// The cwd prompt: the path is home-collapsed. Path values expand raw; `{:}`
/// forces shell quoting.
pub fn format_prompt(
    template: &str,
    cwd: &Path,
) -> String {
    let path: Cow<'_, str> = match cwd.strip_prefix(__home()) {
        Ok(stripped) => Cow::Owned(
            PathBuf::from("~")
                .join(stripped)
                .to_string_lossy()
                .into_owned(),
        ),
        Err(_) => cwd.to_string_lossy(),
    };
    render(
        &PathHost {
            cwd: path.clone(),
            path,
            tail: None,
            raw: true,
        },
        template,
    )
}

// ----------------------------------------------------------------- TESTS

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "/home/you/docs/report.md";

    /// The expectations below are written POSIX-style while the formatter joins
    /// path components with the platform separator, so normalize it away.
    fn posix(s: String) -> String {
        s.replace(std::path::MAIN_SEPARATOR, "/")
    }

    /// Shell-quoted form of a value, as the formatter emits it for non-raw
    /// fields on this platform: POSIX `'\''`, PowerShell doubled `''`, or
    /// cmd's `"`/`%%`.
    fn quoted(s: &str) -> String {
        posix(cba::broc::shell_quote(s).unwrap())
    }

    fn render<H: Host>(
        host: &H,
        template: &str,
    ) -> String {
        posix(super::render(host, template))
    }

    fn format_item(
        template: &str,
        item: &PathItem,
    ) -> String {
        posix(super::format_item(template, item))
    }

    fn format_prompt(
        template: &str,
        cwd: &Path,
    ) -> String {
        posix(super::format_prompt(template, cwd))
    }

    fn path(template: &str) -> String {
        render(
            &PathHost {
                path: Cow::Borrowed(P),
                tail: None,
                cwd: Cow::Borrowed("/home/you"),
                raw: false,
            },
            template,
        )
    }

    fn tied(
        template: &str,
        item: &PathItem,
        index: Option<u32>,
    ) -> String {
        struct TestHost<'a> {
            item: &'a PathItem,
            index: Option<u32>,
        }
        impl Host for TestHost<'_> {
            fn current(&self) -> Option<Ctx<'_>> {
                Some(Ctx {
                    index: self.index,
                    path: has_dest(self.item).then(|| self.item.path.to_string_lossy()),
                    tail: Some(self.item.tail_raw()),
                })
            }
            fn selection(&self) -> Vec<Ctx<'_>> {
                self.current().into_iter().collect()
            }
            fn cwd(&self) -> Cow<'_, str> {
                Cow::Borrowed("/home/you")
            }
        }
        render(&TestHost { item, index }, template)
    }

    fn multi<'a>(
        paths: &'a [&'a str],
        template: &str,
    ) -> String {
        struct TestHost<'a> {
            paths: &'a [&'a str],
        }
        impl Host for TestHost<'_> {
            fn current(&self) -> Option<Ctx<'_>> {
                self.paths.first().map(|p| Ctx {
                    index: Some(0),
                    path: (!p.is_empty()).then_some(Cow::Borrowed(*p)),
                    tail: None,
                })
            }
            fn selection(&self) -> Vec<Ctx<'_>> {
                self.paths
                    .iter()
                    .enumerate()
                    .map(|(i, p)| Ctx {
                        index: Some(i as u32),
                        path: (!p.is_empty()).then_some(Cow::Borrowed(*p)),
                        tail: None,
                    })
                    .collect()
            }
            fn cwd(&self) -> Cow<'_, str> {
                Cow::Borrowed("/home/you")
            }
        }
        render(&TestHost { paths }, template)
    }

    #[test]
    fn line_and_slices() {
        assert_eq!(path("{}"), format!("'{P}'"));
        assert_eq!(path("{=}"), P);
        assert_eq!(path("{0:-1}"), "'/home/you/docs'");
        assert_eq!(path("{-1:0}"), "'report.md'");
        assert_eq!(path("{-1=0}"), "report.md");
        assert_eq!(path("{1:3}"), "'home/you'");
        assert_eq!(path("{0=0}"), P);
        assert_eq!(path("{:}"), format!("'{P}'"));
        assert_eq!(path("{100:0}"), "''");
        assert_eq!(path("{-100:0}"), format!("'{P}'"));
        assert_eq!(path("{0=-1}"), "/home/you/docs");
        assert_eq!(path("{=}"), P);
    }

    #[test]
    fn cwd_slices() {
        assert_eq!(path("{1.3}"), "home/you");
        assert_eq!(path("{.}"), "/home/you");
    }

    #[test]
    fn quotes_and_escapes() {
        let p = PathHost {
            path: Cow::Borrowed("/tmp/it's here"),
            tail: None,
            cwd: Cow::Borrowed("/tmp"),
            raw: false,
        };
        assert_eq!(render(&p, "{}"), quoted("/tmp/it's here"));
        assert_eq!(render(&p, "{=}"), "/tmp/it's here");
        assert_eq!(render(&p, r"\{}\n"), "{}\n".replace("\\n", "\n"));
        assert_eq!(render(&p, "a\\tb"), "a\tb");
        assert_eq!(render(&p, r"\{tail}"), "{tail}");
    }

    #[test]
    fn raw_hosts_quote_only_on_request() {
        let p = PathHost {
            path: Cow::Borrowed("/tmp/it's here"),
            tail: None,
            cwd: Cow::Borrowed("/tmp"),
            raw: true,
        };
        assert_eq!(render(&p, "{}"), "/tmp/it's here");
        assert_eq!(render(&p, "{:}"), quoted("/tmp/it's here"));
        assert_eq!(render(&p, "{=}"), "/tmp/it's here");
        assert_eq!(render(&p, "{0:-1}"), "'/tmp'");
        assert_eq!(render(&p, "{0=-1}"), "/tmp");
        assert_eq!(render(&p, "{+}"), "/tmp/it's here");
        assert_eq!(render(&p, "pre{}post"), "pre/tmp/it's herepost");
    }

    #[test]
    fn tail_column() {
        let mut item = PathItem::new_unchecked(PathBuf::from(P));
        item.tail = Ok(["12:3: fn main() {".to_string(), "Override".to_string()]);
        // state host (commands, previews: an item plus its result index)
        assert_eq!(tied("{t}", &item, Some(7)), "12:3: fn main() {");
        assert_eq!(tied("{tail}", &item, Some(7)), "12:3: fn main() {");
        // the display override never surfaces through the tail key
        assert!(!tied("{t}", &item, Some(7)).contains("Override"));
        assert_eq!(tied("{#}", &item, Some(7)), "7");
        // multi over one item: the per-item columns, raw
        assert_eq!(tied("{+t}", &item, Some(7)), "12:3: fn main() {");
        assert_eq!(tied("{+tail}", &item, Some(7)), "12:3: fn main() {");
        assert_eq!(tied("{+#}", &item, Some(7)), "7");
        assert_eq!(tied("{+}", &item, Some(7)), format!("'{P}'"));

        // per-item output printing: the item is the line, no result index
        assert_eq!(format_item("{t}", &item), "12:3: fn main() {");
        assert_eq!(format_item("{-1=0}", &item), "report.md");
        assert_eq!(format_item("{}", &item), P);
        assert_eq!(format_item("{:}", &item), format!("'{P}'"));
        assert_eq!(format_item("{#}", &item), "{#}");

        // item-less contexts: both literal
        assert_eq!(path("{t}"), "{t}");
        assert_eq!(path("{tail}"), "{tail}");
        assert_eq!(path("{#}"), "{#}");
    }

    #[test]
    fn multi_selection() {
        let paths = ["a/first.txt", "b/second.txt"];
        assert_eq!(multi(&paths, "{+}"), "'a/first.txt' 'b/second.txt'");
        assert_eq!(multi(&paths, "{0+1}"), "'a' 'b'");
        assert_eq!(multi(&paths, "{-1+0}"), "'first.txt' 'second.txt'");
        assert_eq!(multi(&paths, "{0+0}"), "'a/first.txt' 'b/second.txt'");
        assert_eq!(multi(&[], "{+}"), "");
        assert_eq!(multi(&paths, "{+.}"), "{+.}");
        // one delimiter per spec: no raw multi
        assert_eq!(multi(&paths, "{+=}"), "{+=}");
        assert_eq!(multi(&paths, "{+0:1}"), "{+0:1}");
        // per-item columns: indexes here, tails absent from this host
        assert_eq!(multi(&paths, "{+#}"), "0 1");
        assert_eq!(multi(&paths, "{+t}"), "");
    }

    #[test]
    fn truncation() {
        assert_eq!(path("{2~2}"), "/home…/docs/report.md");
        assert_eq!(path("{~2}"), "…/docs/report.md");
        assert_eq!(path("{2~}"), "/home");
        assert_eq!(path("{9~9}"), P);
        // truncation with no components left is empty, not the whole path
        assert_eq!(path("{~}"), "");
        assert_eq!(path("{1~1}"), "/…/report.md");
        assert_eq!(path("{~a:2}"), "{~a:2}");
    }

    #[test]
    fn prompt_quotes_and_truncates() {
        let cwd = Path::new("/zzz/q/w/e/r");
        assert_eq!(format_prompt("{}", cwd), "/zzz/q/w/e/r");
        assert_eq!(format_prompt("{:}", cwd), "'/zzz/q/w/e/r'");
        assert_eq!(format_prompt("{=}", cwd), "/zzz/q/w/e/r");
        assert_eq!(format_prompt("{2~2}", cwd), "/zzz…/e/r");
        assert_eq!(format_prompt("{2:2}", cwd), "''");
        assert_eq!(format_prompt("{1:3}", cwd), "'zzz/q'");
        // `{S.E}` is a slice of the collapsed cwd, `{S~E}` a truncation of it
        assert_eq!(format_prompt("{1.3}", cwd), "zzz/q");
        assert_eq!(format_prompt("{t}", cwd), "{t}");
    }

    #[test]
    fn prompt_collapses_home() {
        let cwd = __home().join("a/b/c");
        assert_eq!(format_prompt("{=}", &cwd), "~/a/b/c");
        assert_eq!(format_prompt("{1~1}", &cwd), "~…/c");
    }

    #[test]
    fn invalid_specs_stay_literal() {
        for template in [
            "{foo}", "{!}", "{1..3}", "{tail:0}", "{%}", "{=t}", "{=tail}", "{=#}", "{=0:0}",
            "{=0:-1}", "{+:}", "{0+~1}", "{-1~0}", "{1..}", "{-}", "{t+}", "{+0+1}",
        ] {
            assert_eq!(path(template), template, "{template}");
        }
        assert_eq!(path("{"), "{");
        assert_eq!(path("{unclosed"), "{unclosed");
    }

    #[test]
    fn missing_dest_aborts_dest_templates_and_filters_multi() {
        let mut empty = PathItem::new_unchecked(PathBuf::new());
        empty.tail = Ok(["meta".into(), "work".into()]);
        assert_eq!(tied("lessfilter {}", &empty, Some(2)), "");
        assert_eq!(tied("lessfilter {0:-1}", &empty, Some(2)), "");
        assert_eq!(tied("lessfilter {1~1}", &empty, Some(2)), "");
        assert_eq!(tied("cmd {+}", &empty, Some(2)), "");
        // non-dest placeholders stay usable on dest-less rows
        assert_eq!(
            tied("cwd={.} idx={#} tail={t}", &empty, Some(2)),
            "cwd=/home/you idx=2 tail=meta"
        );

        let inactive = PathItem::new_unchecked(PathBuf::from(P));
        inactive.set_mount_state(MountState::Inactive);
        assert_eq!(tied("lessfilter {}", &inactive, Some(0)), "");

        let pending = PathItem::new_unchecked(PathBuf::from(P));
        pending.set_mount_state(MountState::Pending);
        assert_eq!(tied("lessfilter {}", &pending, Some(0)), "");

        let unresponsive = PathItem::new_unchecked(PathBuf::from(P));
        unresponsive.set_mount_state(MountState::Unresponsive);
        assert_eq!(tied("lessfilter {}", &unresponsive, Some(0)), "");

        let mounted = PathItem::new_unchecked(PathBuf::from(P));
        mounted.set_mount_state(MountState::Mounted);
        assert_eq!(
            tied("lessfilter {}", &mounted, Some(0)),
            format!("lessfilter '{P}'")
        );

        // `{+}` keeps only selections with a destination and fails when none remain
        assert_eq!(
            multi(&["", "a/one.txt", "", "b/two.txt"], "cmd {+}"),
            "cmd 'a/one.txt' 'b/two.txt'"
        );
        assert_eq!(multi(&["", ""], "cmd {+}"), "");
    }
}
