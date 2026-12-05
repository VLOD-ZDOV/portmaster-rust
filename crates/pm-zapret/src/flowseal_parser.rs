//! Parser for Flowseal (`Flowseal/zapret-discord-youtube`) `general*.bat` strategy files.

use std::path::Path;

use crate::model::{ZapretFlavor, ZapretProfile};

/// Generates a stable profile ID from a `.bat` filename (e.g. `general (ALT2).bat` -> `flowseal-alt2`).
pub fn profile_id_from_filename(filename: &str) -> String {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename)
        .trim();
    let lower = stem.to_ascii_lowercase();
    let suffix = lower
        .strip_prefix("general")
        .map(str::trim)
        .unwrap_or(lower.as_str());
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in suffix.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "flowseal-general".to_string()
    } else {
        format!("flowseal-{slug}")
    }
}

/// Human-friendly display name from a `.bat` filename.
pub fn display_name_from_filename(filename: &str) -> String {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename)
        .trim();
    format!("Flowseal: {stem}")
}

/// Parses a Flowseal `general*.bat` script into a [`ZapretProfile`].
///
/// Substitutes `%BIN%`, `%LISTS%`, `%LUA%`, `%GameFilter*`, and `%YoutubeWS*`
/// into concrete paths/values and extracts `--wf-tcp-out` / `--wf-udp-out` ports.
pub fn parse_flowseal_bat(
    filename: &str,
    content: &str,
    bin_dir: &Path,
    lists_dir: &Path,
    lua_dir: &Path,
    game_filter: bool,
) -> Option<ZapretProfile> {
    // Join batch caret (`^`) line continuations cleanly.
    let mut logical_lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut continuing = false;

    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed_start = line.trim_start();
        if !continuing
            && (trimmed_start.is_empty()
                || trimmed_start.starts_with("::")
                || trimmed_start.to_ascii_lowercase().starts_with("rem "))
        {
            continue;
        }
        let has_caret = line.trim_end().ends_with('^');
        let piece = if has_caret {
            line.trim_end().strip_suffix('^').unwrap_or(line).trim_end()
        } else {
            line
        };
        if continuing {
            if !current.is_empty() && !piece.trim_start().is_empty() {
                current.push(' ');
            }
            current.push_str(piece.trim_start());
        } else {
            current = piece.to_string();
        }
        if has_caret {
            continuing = true;
        } else {
            continuing = false;
            if !current.trim().is_empty() {
                logical_lines.push(std::mem::take(&mut current));
            }
        }
    }
    if !current.trim().is_empty() {
        logical_lines.push(current);
    }

    // Locate the command line invoking winws2.exe or winws.exe.
    let cmd_line = logical_lines.into_iter().find(|line| {
        let low = line.to_ascii_lowercase();
        low.contains("winws2.exe") || low.contains("winws.exe")
    })?;

    let ensure_sep = |p: &Path| -> String {
        let mut s = p.to_string_lossy().into_owned();
        if !s.ends_with('/') && !s.ends_with('\\') {
            s.push(std::path::MAIN_SEPARATOR);
        }
        s
    };

    let gf = if game_filter { "1024-65535" } else { "12" };
    let expanded = cmd_line
        .replace("%BIN%", &ensure_sep(bin_dir))
        .replace("%LISTS%", &ensure_sep(lists_dir))
        .replace("%LUA%", &ensure_sep(lua_dir))
        .replace("%GameFilterTCP%", gf)
        .replace("%GameFilterUDP%", gf)
        .replace("%GameFilter%", gf)
        .replace("%YoutubeWSOptions%", "")
        .replace("%YoutubeWSProfile%", "");

    // Split into shell tokens while preserving quoted arguments.
    let tokens = split_windows_cmdline(&expanded);
    let exe_idx = tokens.iter().position(|t| {
        let low = t.to_ascii_lowercase();
        low.ends_with("winws2.exe") || low.ends_with("winws.exe")
    })?;

    let args: Vec<String> = tokens
        .into_iter()
        .skip(exe_idx + 1)
        .filter(|t| !t.is_empty())
        .collect();

    if args.is_empty() {
        return None;
    }

    let mut tcp_ports = "80,443".to_string();
    let mut udp_ports = "443".to_string();
    for arg in &args {
        if let Some(v) = arg
            .strip_prefix("--wf-tcp-out=")
            .or_else(|| arg.strip_prefix("--wf-tcp="))
        {
            if !v.is_empty() {
                tcp_ports = v.to_string();
            }
        } else if let Some(v) = arg
            .strip_prefix("--wf-udp-out=")
            .or_else(|| arg.strip_prefix("--wf-udp="))
        {
            if !v.is_empty() {
                udp_ports = v.to_string();
            }
        }
    }

    Some(ZapretProfile {
        id: profile_id_from_filename(filename),
        name: display_name_from_filename(filename),
        flavor: ZapretFlavor::Flowseal,
        description: format!("Imported from Flowseal strategy file {filename}"),
        args,
        tcp_ports,
        udp_ports,
        hostlist: Vec::new(),
        game_filter,
        builtin: true,
        source_file: Some(filename.to_string()),
    })
}

/// Scans `<data_dir>/zapret/flowseal/` for `general*.bat` scripts and parses them.
pub fn load_flowseal_profiles(
    flowseal_data_dir: &Path,
    game_filter: bool,
) -> Vec<ZapretProfile> {
    let Ok(entries) = std::fs::read_dir(flowseal_data_dir) else {
        return Vec::new();
    };
    let bin_dir = flowseal_data_dir.join("bin");
    let lists_dir = flowseal_data_dir.join("lists");
    let lua_dir = flowseal_data_dir.join("lua");

    let mut files: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let low = name.to_ascii_lowercase();
            if low.starts_with("general") && low.ends_with(".bat") && e.path().is_file() {
                Some(name)
            } else {
                None
            }
        })
        .collect();

    files.sort_by(|a, b| {
        let a_main = a.eq_ignore_ascii_case("general.bat");
        let b_main = b.eq_ignore_ascii_case("general.bat");
        b_main.cmp(&a_main).then_with(|| a.cmp(b))
    });

    files
        .into_iter()
        .filter_map(|fname| {
            let content = std::fs::read_to_string(flowseal_data_dir.join(&fname)).ok()?;
            parse_flowseal_bat(&fname, &content, &bin_dir, &lists_dir, &lua_dir, game_filter)
        })
        .collect()
}

fn split_windows_cmdline(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut token_started = false;

    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                token_started = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if token_started {
                    out.push(std::mem::take(&mut cur));
                    token_started = false;
                }
            }
            c => {
                cur.push(c);
                token_started = true;
            }
        }
    }
    if token_started {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flowseal_general_bat() {
        let bat = r#"@echo off
chcp 65001 > nul
set "BIN=%~dp0bin\"
set "LISTS=%~dp0lists\"
set "LUA=%~dp0lua\"

start "zapret: general" /min "%BIN%winws2.exe" --wf-tcp-out=80,443,%GameFilterTCP% --wf-udp-out=443,50000-50100,%GameFilterUDP% %YoutubeWSOptions% ^
--lua-init=@"%LUA%blobs.lua" ^
--lua-init=@"%LUA%zapret-lib.lua" ^
--lua-init=@"%LUA%zapret-antidpi.lua" ^
%YoutubeWSProfile% ^
--name="Youtube" ^
--filter-tcp=443 ^
--hostlist="%LISTS%list-google.txt" ^
--payload=tls_client_hello ^
--lua-desync=multisplit:pos=1:seqovl=681:seqovl_pattern=tls_google:ip_id=zero
"#;
        let profile = parse_flowseal_bat(
            "general (ALT2).bat",
            bat,
            Path::new("/tmp/fs/bin"),
            Path::new("/tmp/fs/lists"),
            Path::new("/tmp/fs/lua"),
            false,
        )
        .expect("should parse bat");
        assert_eq!(profile.id, "flowseal-alt2");
        assert_eq!(profile.name, "Flowseal: general (ALT2)");
        assert_eq!(profile.tcp_ports, "80,443,12");
        assert_eq!(profile.udp_ports, "443,50000-50100,12");
        assert!(profile
            .args
            .iter()
            .any(|a| a.contains("/tmp/fs/lua/zapret-antidpi.lua") || a.contains(r"\tmp\fs\lua\zapret-antidpi.lua")));
        assert!(profile
            .args
            .iter()
            .any(|a| a == "--lua-desync=multisplit:pos=1:seqovl=681:seqovl_pattern=tls_google:ip_id=zero"));
    }
}
