//! Help documents and paging.
//!
//! [`FsAction::Help`](crate::run::FsAction::Help) pages the generated keybind
//! help (the [`matchmaker::HelpFactory`] built in `start`). While an overlay
//! is focused it instead pages that overlay's authored document from
//! `assets/help`, rendered from the live resolved keybinds by [`render_doc`]:
//! markdown table bind cells are filled and `{Action}` hints in prose are
//! substituted. The document is selected
//! by an [`ExecutionMode`] discriminant in `state.discriminant_payload`, so the
//! pager opens through the usual execute interrupt (terminal suspended, then
//! restored).

use std::{io::Cursor, sync::Arc};

use arc_swap::ArcSwap;
use comfy_table::{ContentArrangement, Row, Table, presets::UTF8_FULL};
use matchmaker::{
    HelpFactory, Line, Span, Text,
    action::Action,
    binds::ResolvedBindMap,
    config::HelpDisplayConfig,
    message::Interrupt,
    resolve_static_preview,
    utils::{span_to_ansi, text_to_ansi},
};
use ratatui::style::{Color, Style};

use crate::{
    aliases::MMState,
    run::{
        FsAction, FsView,
        register::ExecutionMode,
        state::{GLOBAL, STACK, STORE},
    },
    ui::OverlayId,
};

/// Overlay help documents. Their [`ExecutionMode`] discriminants select which
/// authored document the help interrupt handler pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayHelp {
    Menu,
    Queue,
    Options,
    ItemOptions,
}

impl OverlayHelp {
    fn execution_mode(self) -> ExecutionMode {
        match self {
            Self::Menu => ExecutionMode::HelpMenu,
            Self::Queue => ExecutionMode::HelpQueue,
            Self::Options => ExecutionMode::HelpOptions,
            Self::ItemOptions => ExecutionMode::HelpItemOptions,
        }
    }

    fn from_execution_mode(mode: ExecutionMode) -> Option<Self> {
        match mode {
            ExecutionMode::HelpMenu => Some(Self::Menu),
            ExecutionMode::HelpQueue => Some(Self::Queue),
            ExecutionMode::HelpOptions => Some(Self::Options),
            ExecutionMode::HelpItemOptions => Some(Self::ItemOptions),
            _ => None,
        }
    }

    fn contents(self) -> &'static str {
        match self {
            Self::Menu => include_str!("../../../assets/help/menu.txt"),
            Self::Queue => include_str!("../../../assets/help/queue.txt"),
            Self::Options => include_str!("../../../assets/help/options.txt"),
            Self::ItemOptions => include_str!("../../../assets/help/item_options.txt"),
        }
    }

    /// The overlay this document belongs to, for reopening it after paging.
    fn overlay_index(self) -> usize {
        match self {
            Self::Menu => OverlayId::Menu.index(),
            Self::Queue => OverlayId::Queue.index(),
            Self::Options => OverlayId::Options.index(),
            Self::ItemOptions => OverlayId::Queue.index(),
        }
    }
}

/// Help entries appended to the menu's Action Guidance section: the visible
/// custom actions, with their non-empty `help` field.
#[derive(Debug, Clone)]
pub struct MenuActionHelp(pub Vec<(String, String)>);

/// Request an overlay's help document on `state`.
///
/// Sets the document discriminant, raises `Interrupt::Execute`, and leaves
/// overlay closure to the caller.
pub fn request_overlay_help(
    document: OverlayHelp,
    state: &mut MMState<'_>,
) {
    request_overlay_help_with(document, None, state);
}

/// Request menu help with the visible custom actions' guidance appended.
///
/// Guidance passes through [`STORE`]; the pager request is set on `state`.
pub fn request_menu_help(
    actions: Vec<(String, String)>,
    state: &mut MMState<'_>,
) {
    request_overlay_help_with(OverlayHelp::Menu, Some(actions), state);
}

/// Raise the help interrupt on `state`, passing menu guidance through
/// [`STORE`] when present.
fn request_overlay_help_with(
    document: OverlayHelp,
    menu_help: Option<Vec<(String, String)>>,
    state: &mut MMState<'_>,
) {
    match menu_help {
        Some(actions) => STORE::set(MenuActionHelp(actions)),
        None => {
            STORE::take::<MenuActionHelp>();
        }
    }
    state.discriminant_payload = Some(document.execution_mode().discriminant());
    state.set_interrupt(Interrupt::Execute, String::new());
}

/// Claim the help discriminants on `Interrupt::Execute`.
pub(super) fn register_help_handler(
    mm: &mut crate::run::FsMatchmaker,
    help_factory: HelpFactory,
    help_config: HelpDisplayConfig,
    binds: Arc<ArcSwap<ResolvedBindMap<crate::run::FsAction>>>,
) {
    mm.register_interrupt_handler(Interrupt::Execute, move |state| {
        let Some(payload) = state.discriminant_payload else {
            return;
        };

        let Some(mode) = ExecutionMode::from_discriminant_for_help(payload) else {
            return;
        };
        // the pager draws fullscreen, so tables may use the whole terminal
        let width = state.ui.full_area().width;
        if mode == ExecutionMode::Help {
            state.discriminant_payload = None;
            state.clear_interrupt();

            let loaded_binds = binds.load();
            let resolved = resolve_static_preview(&Text::default(), &help_factory, &help_config);
            let heading = help_config.heading_style();
            let mut binds = vec![Line::styled("Binds", heading)];
            binds.extend(resolved.lines);
            let out = if STACK::with_current(|p| matches!(p, FsView::Mounts { .. })) {
                let doc = mounts_extra_help(&loaded_binds, width);
                let mut text = Text::from(styled_headings(&doc, heading));
                text.lines.push(Line::from(""));
                text.lines.extend(binds);
                text
            } else {
                let mut text = Text::from(binds);
                // View-specific guidance follows the binds.
                if let Some(extra) = view_extra_help(&loaded_binds, heading) {
                    text.lines.extend(extra);
                }
                text
            };
            let ansi_text = text_to_ansi(&out);
            let _ = crate::pager::page_reader(Cursor::new(ansi_text.into_bytes()), true);
            return;
        }

        let Some(document) = OverlayHelp::from_execution_mode(mode) else {
            return;
        };
        state.discriminant_payload = None;
        state.clear_interrupt();

        let mut page = render_doc(document.contents(), &binds.load(), width);
        if document == OverlayHelp::Menu {
            let actions = STORE::take::<MenuActionHelp>()
                .map(|help| help.0)
                .unwrap_or_default();
            page = append_menu_action_help(page, actions);
        }
        let _ = crate::pager::page_reader(Cursor::new(page.into_bytes()), true);
        // return to the overlay that asked for the document
        GLOBAL::send_action(Action::Overlay(document.overlay_index()));
    });
}

/// Color the mount status marker bullets in the mounts help document with
/// their exact ratatui theme colors.
fn color_mount_markers(doc: &str) -> String {
    const MARKERS: [(&str, &str, Color); 5] = [
        ("●", "Mounted", Color::Green),
        ("●", "Pending", Color::Cyan),
        ("●", "Failed", Color::Red),
        ("●", "Unresponsive", Color::Yellow),
        ("○", "Inactive", Color::DarkGray),
    ];
    let mut out = doc.to_string();
    for (glyph, label, color) in MARKERS {
        let needle = format!("{glyph} {label}");
        let colored = span_to_ansi(&Span::styled(glyph, Style::default().fg(color)));
        let replacement = format!("{colored} {label}");
        out = out.replace(&needle, &replacement);
    }
    out
}

/// Collapse actions that share a description into one entry: the names in
/// menu order, and the description they share.
fn group_by_help(actions: Vec<(String, String)>) -> Vec<(Vec<String>, String)> {
    let mut groups: Vec<(Vec<String>, String)> = Vec::new();
    for (name, help) in actions {
        match groups
            .iter_mut()
            .find(|(_, shared)| shared.trim() == help.trim())
        {
            Some((names, _)) => names.push(name),
            None => groups.push((vec![name], help)),
        }
    }
    groups
}

/// Append the visible custom menu actions' guidance to the authored menu
/// document. Each entry is an action name (or the comma-separated names of the
/// actions sharing a description) followed by its indented help and a blank
/// line.
fn append_menu_action_help(
    mut doc: String,
    actions: Vec<(String, String)>,
) -> String {
    if actions.is_empty() {
        return doc;
    }
    if !doc.ends_with('\n') {
        doc.push('\n');
    }
    if !doc.ends_with("\n\n") {
        doc.push('\n');
    }
    for (names, help) in group_by_help(actions) {
        doc.push_str(&names.join(", "));
        doc.push('\n');
        for line in help.lines() {
            doc.push_str("  ");
            doc.push_str(line);
            doc.push('\n');
        }
        doc.push('\n');
    }
    doc
}

/// A titled guidance section: a leading blank line, the heading line, then the
/// body lines.
fn help_section(
    style: Style,
    title: &str,
    body: &str,
) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(""), Line::styled(title.to_string(), style)];
    lines.extend(body.lines().map(|line| Line::from(line.to_string())));
    lines
}

/// Extra guidance for views whose behavior is not obvious from the binds
/// alone. The text follows the bind list.
fn view_extra_help(
    binds: &ResolvedBindMap<FsAction>,
    heading: Style,
) -> Option<Vec<Line<'static>>> {
    STACK::with_current(|view| match view {
        FsView::Nav { .. } => Some(nav_extra_help(binds, heading)),
        FsView::Search { .. } => Some(search_extra_help(binds, heading)),
        FsView::Programs { .. } => Some(programs_extra_help(binds, heading)),
        _ => None,
    })
}

fn mounts_extra_help(
    binds: &ResolvedBindMap<FsAction>,
    width: u16,
) -> String {
    let page = render_doc(include_str!("../../../assets/help/mount.txt"), binds, width);
    color_mount_markers(&page)
}

/// Convert setext headings (`Title` followed by a line of `-`) into styled
/// title lines, dropping the underline rows.
fn styled_headings(
    doc: &str,
    style: Style,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut rows = doc.lines().peekable();
    while let Some(row) = rows.next() {
        if rows.peek().is_some_and(|next| is_setext_underline(next)) {
            rows.next();
            lines.push(Line::styled(row.to_string(), style));
        } else {
            lines.push(Line::from(row.to_string()));
        }
    }
    lines
}

fn is_setext_underline(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.len() > 1 && trimmed.chars().all(|c| c == '-')
}

fn nav_extra_help(
    binds: &ResolvedBindMap<FsAction>,
    heading: Style,
) -> Vec<Line<'static>> {
    let options = bind_keys(&FsAction::ShowOptions.into(), binds);
    let back = keys_or_unbound(FsAction::Back.into(), binds);
    let advance = keys_or_unbound(FsAction::Advance.into(), binds);
    let backward = keys_or_unbound(Action::BackwardChar, binds);
    let forward = keys_or_unbound(Action::ForwardChar, binds);

    let overlay = if options.is_empty() {
        "The options overlay adjusts filters and sorting.".to_owned()
    } else {
        format!("The options overlay ({options}) adjusts filters and sorting.")
    };
    let usage = format!(
        "The basic view in f:st, listing the contents of a directory. Type \
         to filter the list; Enter accepts the highlighted item.\n\n\
         {overlay} Press up on the first result to focus the current directory: \
         the prompt then shows that directory and actions apply to it instead of \
         the highlighted item."
    );
    let navigation = format!(
        "{back} / {advance} move between directories; {backward} / {forward} \
         move within the query."
    );

    let mut lines = help_section(heading, "Usage", &usage);
    lines.extend(help_section(heading, "Navigation", &navigation));
    lines
}

fn search_extra_help(
    binds: &ResolvedBindMap<FsAction>,
    heading: Style,
) -> Vec<Line<'static>> {
    let toggle = keys_or_unbound(FsAction::Search.into(), binds);

    help_section(
        heading,
        "Usage",
        &format!(
            "{toggle} toggles between searching for a new pattern and filtering \
             the (filenames of the) matches already found."
        ),
    )
}

fn programs_extra_help(
    binds: &ResolvedBindMap<FsAction>,
    heading: Style,
) -> Vec<Line<'static>> {
    let accept = keys_or_unbound(Action::Accept, binds);
    let print = keys_or_unbound(Action::Print(String::new()), binds);

    help_section(
        heading,
        "Usage",
        &format!(
            "Lists the programs on your system according to frecency. {accept} runs the \
             highlighted one on the items the view was opened with; {print} runs it \
             without exiting."
        ),
    )
}

/// The printable triggers bound to exactly `action`, or `<unbound>` when none.
fn keys_or_unbound(
    action: Action<FsAction>,
    binds: &ResolvedBindMap<FsAction>,
) -> String {
    let keys = bind_keys(&action, binds);
    if keys.is_empty() {
        "<unbound>".to_string()
    } else {
        keys
    }
}

/// Render an authored document against the resolved keybinds: `{Action}`
/// hints in prose are substituted, then markdown table bind cells are filled.
fn render_doc(
    doc: &str,
    binds: &ResolvedBindMap<crate::run::FsAction>,
    width: u16,
) -> String {
    fill_bind_column(&substitute_key_hints(doc, binds), binds, width)
}

/// Replace every `{Action}` placeholder in `doc` with the printable triggers
/// bound to that action, or `<unbound>` when there are none. Text that does not
/// parse as an action is kept verbatim, so command templates written as `{}`
/// and `{+}` survive.
fn substitute_key_hints(
    doc: &str,
    binds: &ResolvedBindMap<crate::run::FsAction>,
) -> String {
    let mut out = String::with_capacity(doc.len());
    let mut rest = doc;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inner = &after[..close];
        match inner.parse::<Action<crate::run::FsAction>>() {
            Ok(action) => out.push_str(&keys_or_unbound(action, binds)),
            Err(_) => {
                out.push('{');
                out.push_str(inner);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// Fill markdown table bind cells in `doc` from resolved triggers for each
/// action. Unbound actions keep an empty bind cell. Tables wrap to `width`.
fn fill_bind_column(
    doc: &str,
    binds: &ResolvedBindMap<crate::run::FsAction>,
    width: u16,
) -> String {
    let mut out = String::with_capacity(doc.len());
    let mut table: Option<Vec<Vec<String>>> = None;

    let flush = |table: &mut Option<Vec<Vec<String>>>, out: &mut String| {
        if let Some(rows) = table.take() {
            out.push_str(&render_table(rows, binds, width));
            out.push('\n');
        }
    };

    for line in doc.lines() {
        match markdown_row(line) {
            Some(cells) => {
                let rows = table.get_or_insert_with(Vec::new);
                // the `|---|` separator only exists to make the source valid
                // markdown; comfy-table draws its own rules
                if !cells
                    .first()
                    .is_some_and(|cell| cell.chars().all(|c| c == '-') || cell.is_empty())
                {
                    rows.push(cells);
                }
            }
            None => {
                flush(&mut table, &mut out);
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    flush(&mut table, &mut out);

    out
}

/// Split a `| a | b | c |` markdown row into trimmed cells.
fn markdown_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|')?.strip_suffix('|')?;
    Some(
        inner
            .split('|')
            .map(|cell| cell.trim().to_string())
            .collect(),
    )
}

fn render_table(
    rows: Vec<Vec<String>>,
    binds: &ResolvedBindMap<crate::run::FsAction>,
    width: u16,
) -> String {
    let mut rows = rows.into_iter();
    let Some(header) = rows.next() else {
        return String::new();
    };

    let mut table = Table::new();
    table.load_style(UTF8_FULL);
    table.set_content_arrangement(ContentArrangement::Dynamic);
    // `Dynamic` only wraps against a width, and it would otherwise read that
    // from stdout, which is a pipe under the shell widgets (`$(fs ...)`).
    table.set_width(width);
    table.set_header(Row::from(header));

    for mut cells in rows {
        let action = cells
            .first()
            .and_then(|cell| cell.parse::<Action<crate::run::FsAction>>().ok());
        if let Some(bind) = cells.get_mut(1)
            && bind.is_empty()
            && let Some(action) = &action
        {
            *bind = bind_keys(action, binds);
        }
        table.add_row(Row::from(cells));
    }

    table.to_string()
}

/// The printable triggers bound to exactly `action`, sorted and deduplicated.
fn bind_keys(
    action: &Action<crate::run::FsAction>,
    binds: &ResolvedBindMap<crate::run::FsAction>,
) -> String {
    let mut keys: Vec<String> = binds
        .iter()
        .filter(|(_, actions)| actions.len() == 1 && actions[0] == *action)
        .map(|(kind, _)| kind.to_string())
        .collect();
    keys.sort();
    keys.dedup();
    keys.join(", ")
}
