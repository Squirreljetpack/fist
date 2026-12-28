use cba::{broc::current_shell, prints};

use crate::cli::clap_tools::ShellCommand;

pub fn default_dir_widget_bind(shell: &str) -> &'static str {
    match shell {
        "fish" | "bash" => "\\e[1;2D",
        "nu" | "nushell" => "shift+left",
        "pwsh" | "powershell" | "ps1" => "Shift+LeftArrow",
        _ => "^[[1;2D",
    }
}

pub fn default_file_widget_bind(shell: &str) -> &'static str {
    match shell {
        "fish" | "bash" => "\\e[1;2C",
        "nu" | "nushell" => "shift+right",
        "pwsh" | "powershell" | "ps1" => "Shift+RightArrow",
        _ => "^[[1;2C",
    }
}

pub fn default_rg_widget_bind(shell: &str) -> &'static str {
    match shell {
        "fish" | "bash" => "\\e[1;2B",
        "nu" | "nushell" => "shift+down",
        "pwsh" | "powershell" | "ps1" => "Shift+DownArrow",
        _ => "^[[1;2B",
    }
}

pub fn parse_nushell_key(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    let parts: Vec<&str> = raw
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }

    let keycode = parts.last().unwrap().to_string();
    let mod_str = match parts.len() {
        1 => "none".to_string(),
        2 => parts[0].to_string(),
        _ => format!("[{}]", parts[..parts.len() - 1].join(" ")),
    };

    Some((mod_str, keycode))
}

fn generate_nushell_keybindings(
    dir_bind: Option<(String, String)>,
    file_bind: Option<(String, String)>,
    rg_bind: Option<(String, String)>,
) -> String {
    let mut entries = Vec::new();
    if let Some((m, k)) = dir_bind {
        entries.push(format!(
            r#"            {{
                name: fist_dir_widget
                modifier: {m}
                keycode: {k}
                mode: [emacs vi_insert vi_normal]
                event: {{
                    send: executehostcommand
                    cmd: "__fist_dir_widget"
                }}
            }}"#
        ));
    }
    if let Some((m, k)) = file_bind {
        entries.push(format!(
            r#"            {{
                name: fist_file_widget
                modifier: {m}
                keycode: {k}
                mode: [emacs vi_insert vi_normal]
                event: {{
                    send: executehostcommand
                    cmd: "__fist_file_widget"
                }}
            }}"#
        ));
    }
    if let Some((m, k)) = rg_bind {
        entries.push(format!(
            r#"            {{
                name: fist_rg_widget
                modifier: {m}
                keycode: {k}
                mode: [emacs vi_insert vi_normal]
                event: {{
                    send: executehostcommand
                    cmd: "__fist_rg_widget"
                }}
            }}"#
        ));
    }

    if entries.is_empty() {
        String::new()
    } else {
        format!(
            r#"export-env {{
    $env.config = (
        $env.config?
        | default {{}}
        | upsert keybindings {{ default [] }}
    )

    $env.config.keybindings = (
        $env.config.keybindings
        | append [
{}
        ]
    )
}}"#,
            entries.join("\n")
        )
    }
}

pub fn generate_shell(
    ShellCommand {
        z_name,
        z_dot_args,
        z_slash_args,
        z_dir_args,
        open_name,
        open_args,
        open_cmd,
        dir_widget_bind,
        file_widget_bind,
        rg_widget_bind,
        file_open_cmd,
        rg_open_cmd,
        dir_widget_args,
        file_widget_args,
        rg_widget_args,
        aliases,
        nav_name,
        shell,
    }: &ShellCommand,
    path: &str,
) -> String {
    let raw_tag = shell.clone().unwrap_or_else(current_shell).to_ascii_lowercase();
    let tag = raw_tag.strip_suffix(".exe").unwrap_or(&raw_tag);
    let mut s = match tag {
        "fish" => include_str!("../assets/shell/shell.fish").to_string(),
        "nu" | "nushell" => include_str!("../assets/shell/shell.nu").to_string(),
        "pwsh" | "powershell" | "ps1" => include_str!("../assets/shell/shell.ps1").to_string(),
        _ => filter_by_tag(include_str!("../assets/shell/shell.sh"), tag),
    };
    if *aliases {
        s.push_str("\n\n");
        let a = match tag {
            "fish" => include_str!("../assets/shell/aliases.fish").to_string(),
            "nu" | "nushell" => include_str!("../assets/shell/aliases.nu").to_string(),
            "pwsh" | "powershell" | "ps1" => include_str!("../assets/shell/aliases.ps1").to_string(),
            _ => filter_by_tag(include_str!("../assets/shell/aliases.sh"), tag),
        };
        s.push_str(&a);
    }

    // PowerShell function names are case-insensitive, so `Z` would overwrite `z`.
    let resolved_open_name =
        if matches!(tag, "pwsh" | "powershell" | "ps1") && open_name.eq_ignore_ascii_case(z_name) {
            "zo"
        } else {
            open_name.as_str()
        };

    let dir_bind = dir_widget_bind
        .as_deref()
        .unwrap_or_else(|| default_dir_widget_bind(tag));
    let file_bind = file_widget_bind
        .as_deref()
        .unwrap_or_else(|| default_file_widget_bind(tag));
    let rg_bind = rg_widget_bind
        .as_deref()
        .unwrap_or_else(|| default_rg_widget_bind(tag));

    let nu_keybindings = if tag == "nu" || tag == "nushell" {
        generate_nushell_keybindings(
            parse_nushell_key(dir_bind),
            parse_nushell_key(file_bind),
            parse_nushell_key(rg_bind),
        )
    } else {
        String::new()
    };

    s.replace("$${Z_NAME}", z_name)
        .replace("$${Z_DOT_ARGS}", z_dot_args)
        .replace("$${Z_SLASH_ARGS}", z_slash_args)
        .replace("$${Z_DIR_ARGS}", z_dir_args)
        //
        .replace("$${OPEN_NAME}", resolved_open_name)
        .replace("$${OPEN_ARGS}", open_args)
        .replace("$${OPEN_CMD}", open_cmd)
        //
        .replace("$${DIRW_BIND}", dir_bind)
        .replace("$${FILEW_BIND}", file_bind)
        .replace("$${RGW_BIND}", rg_bind)
        //
        .replace("$${NU_KEYBINDINGS_BLOCK}", &nu_keybindings)
        //
        .replace("$${FILEW_CMD}", file_open_cmd.as_ref().unwrap_or(open_cmd))
        .replace("$${RGW_CMD}", rg_open_cmd.as_ref().unwrap_or(open_cmd))
        //
        .replace("$${DIRW_ARGS}", dir_widget_args)
        .replace("$${FILEW_ARGS}", file_widget_args)
        .replace("$${RGW_ARGS}", rg_widget_args)
        //
        .replace("$${NAV_NAME}", nav_name)
        .replace("$${BINARY_PATH}", path)
}

pub fn print_shell(
    cmd: &ShellCommand,
    path: &str,
) {
    let s = generate_shell(cmd, path);
    prints!(s)
}

pub fn filter_by_tag(
    content: &str,
    tag: &str,
) -> String {
    let mut hide = false;
    let mut out = Vec::new();
    let matches = |after: &str| {
        let first_word = after.split_whitespace().next().unwrap_or("");
        first_word.split(',').any(|seg| seg == tag)
    };

    for line in content.lines() {
        if line.is_empty() {
            continue;
        }
        let (before, after_hash) = match line.find("#:") {
            Some(idx) => (&line[..idx], Some(&line[idx + 2..])),
            None => {
                // trim comments
                if let Some(idx) = line.find("# ") {
                    if line[..idx].trim().is_empty() {
                        continue;
                    }
                }
                (line, None)
            }
        };

        if let Some(after) = after_hash {
            // toggle directive: line begins with '#:'
            if before.trim().is_empty() {
                if after.is_empty() {
                    hide = false;
                    continue;
                }

                hide = !matches(after);
                continue;
            }

            if hide {
                continue;
            }

            if matches(after) {
                out.push(before.trim_end());
            }
        } else if !hide {
            out.push(line);
        }
    }

    out.join("\n")
}
