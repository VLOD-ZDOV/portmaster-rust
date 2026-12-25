//! Parser for Flowseal (`Flowseal/zapret-discord-youtube`) `general*.bat` strategy files.

use std::collections::HashMap;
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

/// Mirrors `service.bat :youtube_ws_status`: `ws-disorder` is enabled by default
/// when `utils/youtube_ws.enabled` is absent.
fn flowseal_youtube_ws_vars(lua_dir: &Path) -> (String, String) {
    let mode = lua_dir
        .parent()
        .map(|root| root.join("utils").join("youtube_ws.enabled"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|content| {
            content.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                key.trim()
                    .eq_ignore_ascii_case("mode")
                    .then(|| value.trim().to_ascii_lowercase())
            })
        })
        .unwrap_or_else(|| "ws-disorder".to_string());

    let (actions, extra) = match mode.as_str() {
        "ws-fake" => (
            "--lua-desync=fake:blob=gz:tcp_seq=-10000:tcp_ack=-66000:ip_id=zero:repeats=5 --lua-desync=multidisorder:pos=1,midsld:ip_id=zero",
            " --blob=gz:0x00000000",
        ),
        "ws-disorder" => (
            "--lua-desync=multidisorder:pos=1,midsld-1:ip_id=zero",
            "",
        ),
        "ws-disorder2" => (
            "--lua-desync=multidisorder:pos=1,sld+2,midsld+2,endhost-3:ip_id=zero",
            "",
        ),
        // "disabled" (and unknown modes): leave the placeholders empty.
        _ => return (String::new(), String::new()),
    };

    let mut lua_prefix = lua_dir.to_string_lossy().into_owned();
    if !lua_prefix.ends_with(['/', '\\']) {
        lua_prefix.push(std::path::MAIN_SEPARATOR);
    }
    let options = format!(
        "--wf-tcp-empty=1 --ipcache-hostname=1 --lua-init=@\"{lua_prefix}wssize-compensate.lua\" --lua-init=@\"{lua_prefix}wssize-retry.lua\"{extra}"
    );
    let profile = format!(
        "--name=GooglevideoWS --filter-tcp=443 --hostlist-domains=googlevideo.com --payload=all --in-range=-s1 --lua-desync=wssize_first_retry --lua-desync=wssize_compensate --in-range=x --lua-desync=wssize:wsize=1:scale=1 --payload=tls_client_hello {actions} --new"
    );
    (options, profile)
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
        // cmd.exe keeps a caret continuation alive across blank lines.
        if trimmed_start.is_empty()
            || (!continuing
                && (trimmed_start.starts_with("::")
                    || trimmed_start.to_ascii_lowercase().starts_with("rem ")))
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

    // Locate the command line invoking winws2.exe or winws.exe (prefer the actual
    // launch line with `--` flags rather than helper lines such as `taskkill`).
    let cmd_idx = logical_lines
        .iter()
        .position(|line| {
            let low = line.to_ascii_lowercase();
            let trimmed = low.trim_start();
            (low.contains("winws2.exe") || low.contains("winws.exe"))
                && low.contains("--")
                && !trimmed.starts_with("taskkill")
                && !trimmed.starts_with("if ")
                && !trimmed.starts_with("sc ")
        })
        .or_else(|| {
            logical_lines.iter().position(|line| {
                let low = line.to_ascii_lowercase();
                low.contains("winws2.exe") || low.contains("winws.exe")
            })
        })?;
    let mut vars = collect_bat_vars(&logical_lines[..cmd_idx]);
    let cmd_line = logical_lines.swap_remove(cmd_idx);

    let ensure_sep = |p: &Path| -> String {
        let mut s = p.to_string_lossy().into_owned();
        if !s.ends_with('/') && !s.ends_with('\\') {
            s.push(std::path::MAIN_SEPARATOR);
        }
        s
    };

    let gf = if game_filter { "1024-65535" } else { "12" };
    if let Some(root) = bin_dir.parent() {
        vars.insert("~dp0".to_string(), ensure_sep(root));
    }
    vars.insert("bin".to_string(), ensure_sep(bin_dir));
    vars.insert("lists".to_string(), ensure_sep(lists_dir));
    vars.insert("lua".to_string(), ensure_sep(lua_dir));
    vars.insert("gamefiltertcp".to_string(), gf.to_string());
    vars.insert("gamefilterudp".to_string(), gf.to_string());
    vars.insert("gamefilter".to_string(), gf.to_string());
    let (youtube_ws_options, youtube_ws_profile) = flowseal_youtube_ws_vars(lua_dir);
    vars.insert("youtubewsoptions".to_string(), youtube_ws_options);
    vars.insert("youtubewsprofile".to_string(), youtube_ws_profile);

    let expanded = expand_batch_vars(&cmd_line, &vars);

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

    if args.is_empty()
        || args.iter().any(|a| {
            !a.starts_with("--")
                || (a.contains('%')
                    && (!a.starts_with("--lua-init=") || a.starts_with("--lua-init=@")))
        })
    {
        return None;
    }

    let mut tcp_ports = String::new();
    let mut udp_ports = String::new();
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

    if tcp_ports.is_empty() && udp_ports.is_empty() {
        return None;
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
        last_check: None,
    })
}

/// Scans `<data_dir>/zapret/flowseal/` for `general*.bat` scripts and parses them.
pub fn load_flowseal_profiles(flowseal_data_dir: &Path, game_filter: bool) -> Vec<ZapretProfile> {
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
            let parsed = std::fs::read_to_string(flowseal_data_dir.join(&fname))
                .ok()
                .and_then(|content| {
                    parse_flowseal_bat(
                        &fname,
                        &content,
                        &bin_dir,
                        &lists_dir,
                        &lua_dir,
                        game_filter,
                    )
                });
            let Some(mut profile) = parsed else {
                tracing::warn!(%fname, "Flowseal: unreadable or unsupported strategy");
                return None;
            };
            if cfg!(target_os = "linux") {
                // Capture ports are already in tcp_ports/udp_ports for NFQUEUE.
                profile.args.retain(|a| !a.starts_with("--wf-"));
                if profile.args.iter().any(|a| a.starts_with("--dpi-desync"))
                    || !profile.args.iter().any(|a| a.starts_with("--lua-desync="))
                {
                    tracing::warn!(%fname, "Flowseal: expected a zapret2 strategy");
                    return None;
                }
            }
            Some(profile)
        })
        .collect()
}

fn collect_bat_vars(lines: &[String]) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    for line in lines {
        let trimmed = line.trim();
        let rest = if let Some(r) = trimmed
            .strip_prefix("set ")
            .or_else(|| trimmed.strip_prefix("SET "))
        {
            r.trim_start()
        } else {
            let low = trimmed.to_ascii_lowercase();
            let Some(after) = low.strip_prefix("set") else {
                continue;
            };
            if !after.starts_with(char::is_whitespace) {
                continue;
            }
            trimmed[3..].trim_start()
        };
        let rest = rest
            .strip_prefix("/a ")
            .or_else(|| rest.strip_prefix("/A "))
            .unwrap_or(rest)
            .trim();
        let assignment =
            if let Some(inner) = rest.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                inner
            } else {
                rest
            };
        let Some((key, val)) = assignment.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if !key.is_empty() {
            let val = val.trim().trim_matches('"').to_string();
            vars.insert(key, val);
        }
    }
    vars
}

fn expand_batch_vars(input: &str, vars: &HashMap<String, String>) -> String {
    const PERCENT_SENTINEL: char = '\x01';
    let mut current = input.to_string();
    // Two passes handle simple nested references such as `%~dp0bin\` inside `set` values.
    for _ in 0..2 {
        let mut out = String::with_capacity(current.len());
        let bytes = current.as_bytes();
        let mut i = 0;
        let mut changed = false;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'%' {
                    // Defer unescaping `%%` until after all passes so `%%var%%` stays literal.
                    out.push(PERCENT_SENTINEL);
                    i += 2;
                    changed = true;
                    continue;
                }
                if let Some(rel_end) = current[i + 1..].find('%') {
                    let var_name = &current[i + 1..i + 1 + rel_end];
                    if !var_name.contains(char::is_whitespace) {
                        if let Some(val) = vars.get(&var_name.to_ascii_lowercase()) {
                            out.push_str(val);
                            i += 1 + rel_end + 1;
                            changed = true;
                            continue;
                        }
                    }
                }
            }
            let ch = current[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
        current = out;
        if !changed {
            break;
        }
    }
    current.replace(PERCENT_SENTINEL, "%")
}

fn split_windows_cmdline(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut token_started = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                token_started = true;
            }
            '^' if !in_quotes => {
                // cmd.exe escapes the following char outside double quotes (e.g. ^!, ^^, ^&).
                if let Some(next_ch) = chars.next() {
                    cur.push(next_ch);
                    token_started = true;
                }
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
    fn rejects_unresolved_variables_in_resources() {
        let dir = Path::new("/tmp/fs");
        let bat = "winws2.exe --wf-tcp-out=443 --filter-tcp=443 --hostlist=%MISSING%names.txt --lua-desync=multisplit:pos=1";
        assert!(parse_flowseal_bat("general.bat", bat, dir, dir, dir, false).is_none());
    }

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
            .any(|a| a.contains("/tmp/fs/lua/zapret-antidpi.lua")
                || a.contains(r"\tmp\fs\lua\zapret-antidpi.lua")));
        assert!(profile.args.iter().any(|a| a
            == "--lua-desync=multisplit:pos=1:seqovl=681:seqovl_pattern=tls_google:ip_id=zero"));
    }

    #[test]
    fn parses_caret_escapes_case_insensitive_vars_and_custom_set() {
        let bat = r#"@echo off
set "BIN=%~dp0bin\"
set CUSTOM_FLAG=--dpi-desync-repeats=6
start "zapret: alt" /min "%bin%winws2.exe" --wf-tcp=80,443,%gamefilter% --filter-tcp=443 ^
--hostlist="%lists%list-general.txt" --dpi-desync-fake-tls=^! --dpi-desync-fake-quic="%BIN%quic.bin" %custom_flag% ^
--dpi-desync=fake,multisplit
"#;
        let profile = parse_flowseal_bat(
            "general (ALT).bat",
            bat,
            Path::new("/tmp/fs/bin"),
            Path::new("/tmp/fs/lists"),
            Path::new("/tmp/fs/lua"),
            true,
        )
        .expect("should parse ALT bat");
        assert_eq!(profile.tcp_ports, "80,443,1024-65535");
        assert!(profile
            .args
            .contains(&"--dpi-desync-fake-tls=!".to_string()));
        assert!(profile.args.contains(&"--dpi-desync-repeats=6".to_string()));
        assert!(profile
            .args
            .iter()
            .any(|a| a.contains("list-general.txt") && a.contains("lists")));
    }

    #[test]
    fn keeps_caret_continuation_across_blank_lines_and_expands_youtube_ws() {
        let bat = r#"@echo off
set "BIN=%~dp0bin\"
set "LISTS=%~dp0lists\"
set "LUA=%~dp0lua\"

start "zapret: general" /min "%BIN%winws2.exe" --wf-tcp-out=80,443,%GameFilterTCP% --wf-udp-out=443,%GameFilterUDP% %YoutubeWSOptions% ^

--lua-init=@"%LUA%blobs.lua" ^
--lua-init=@"%LUA%zapret-lib.lua" ^

%YoutubeWSProfile% ^
--name="Discord Media" ^
--filter-tcp=2053,2083,2087,2096,8443 ^
--hostlist-domains=discord.media ^
--payload=tls_client_hello ^
--lua-desync=multisplit:pos=1:seqovl=681:seqovl_pattern=tls_google
"#;
        let profile = parse_flowseal_bat(
            "general.bat",
            bat,
            Path::new("/tmp/fs/bin"),
            Path::new("/tmp/fs/lists"),
            Path::new("/tmp/fs/lua"),
            false,
        )
        .expect("should parse bat with blank lines");
        assert!(profile
            .args
            .contains(&"--filter-tcp=2053,2083,2087,2096,8443".to_string()));
        assert!(profile.args.contains(&"--name=Discord Media".to_string()));
        assert!(profile
            .args
            .iter()
            .any(|a| a == "--lua-desync=multisplit:pos=1:seqovl=681:seqovl_pattern=tls_google"));
        assert!(profile.args.contains(&"--wf-tcp-empty=1".to_string()));
        assert!(profile.args.contains(&"--ipcache-hostname=1".to_string()));
        assert!(profile
            .args
            .iter()
            .any(|a| a.starts_with("--name=GooglevideoWS")));
        assert!(profile
            .args
            .iter()
            .any(|a| a.contains("wssize-compensate.lua")));
    }

    #[test]
    fn respects_disabled_youtube_ws_marker() {
        let root = std::env::temp_dir().join(format!("flowseal-ws-test-{}", std::process::id()));
        let lua_dir = root.join("lua");
        std::fs::create_dir_all(root.join("utils")).unwrap();
        std::fs::create_dir_all(&lua_dir).unwrap();
        std::fs::write(
            root.join("utils").join("youtube_ws.enabled"),
            "mode=disabled\n",
        )
        .unwrap();
        let bat = r#"start "zapret" "%BIN%winws2.exe" --wf-tcp-out=443 %YoutubeWSOptions% --name="X" --filter-tcp=443 %YoutubeWSProfile% --lua-desync=fake"#;
        let profile = parse_flowseal_bat(
            "general.bat",
            bat,
            &root.join("bin"),
            &root.join("lists"),
            &lua_dir,
            false,
        )
        .expect("should parse disabled ws bat");
        assert!(!profile.args.iter().any(|a| a.contains("GooglevideoWS")));
        assert!(!profile.args.iter().any(|a| a.contains("wf-tcp-empty")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_taskkill_winws_line_and_preserves_double_percent() {
        let bat = r#"@echo off
taskkill /f /im winws2.exe >nul 2>&1
set "BIN=%~dp0bin\"
set "FOO=expanded"
start "zapret" "%BIN%winws2.exe" --wf-tcp-out=443 --filter-tcp=443 --lua-init="print('%%FOO%%')" --dpi-desync=fake
"#;
        let profile = parse_flowseal_bat(
            "general (ALT3).bat",
            bat,
            Path::new("/tmp/fs/bin"),
            Path::new("/tmp/fs/lists"),
            Path::new("/tmp/fs/lua"),
            false,
        )
        .expect("should parse real launch line");
        assert!(profile.args.contains(&"--filter-tcp=443".to_string()));
        assert!(profile
            .args
            .contains(&"--lua-init=print('%FOO%')".to_string()));
    }
}
