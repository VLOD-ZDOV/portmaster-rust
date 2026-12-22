//! Linux iptables / NFQUEUE wiring for Zapret v2 (`nfqws2`) per-app slots.

#[cfg(target_os = "linux")]
use std::process::Command;

/// Base netfilter mark / NFQUEUE number for Zapret slot 0 (`17200..=17215`).
pub const ZAPRET_MARK_BASE: u32 = 17200;
/// Maximum number of distinct Zapret strategy slots supported concurrently on Linux.
pub const MAX_ZAPRET_SLOTS: usize = 16;
/// Temporary NFQUEUE number used exclusively during auto-tune probes of own PID traffic.
pub const AUTOTUNE_QNUM: u16 = 17299;
/// fwmark bit set by `nfqws2` on reinjected / fake packets (`0x40000000`).
pub const ZAPRET_FWMARK: &str = "0x40000000/0x40000000";

#[cfg(target_os = "linux")]
const CHAIN_ZAPRET: &str = "PORTMASTER-ZAPRET";
#[cfg(target_os = "linux")]
const PORTMASTER_MARK_ACCEPT_FINAL: &str = "1709";

/// Splits a comma-separated port list (e.g. `"80,443,19294-19344"`) into `iptables -m multiport`
/// chunks (replacing `-` with `:`), each obeying iptables' 15-entry multiport limit.
pub fn multiport_chunks(ports: &str) -> Vec<String> {
    let mut items: Vec<(String, usize)> = Vec::new();
    for raw in ports.split(',') {
        let token = raw.trim().replace('-', ":");
        if token.is_empty() {
            continue;
        }
        let valid = if let Some((a, b)) = token.split_once(':') {
            matches!(
                (a.parse::<u16>(), b.parse::<u16>()),
                (Ok(start), Ok(end)) if start >= 1 && start <= end
            )
        } else {
            matches!(token.parse::<u16>(), Ok(p) if p >= 1)
        };
        if !valid {
            continue;
        }
        let cost = if token.contains(':') { 2 } else { 1 };
        if !items.iter().any(|(existing, _)| existing == &token) {
            items.push((token, cost));
        }
    }

    let mut chunks = Vec::new();
    let mut cur = Vec::new();
    let mut cur_cost = 0usize;
    for (tok, cost) in items {
        if !cur.is_empty() && cur_cost + cost > 14 {
            chunks.push(cur.join(","));
            cur.clear();
            cur_cost = 0;
        }
        cur.push(tok);
        cur_cost += cost;
    }
    if !cur.is_empty() {
        chunks.push(cur.join(","));
    }
    chunks
}

#[cfg(target_os = "linux")]
fn run_ipt(bin: &str, args: &[&str]) -> bool {
    Command::new(bin)
        .args(["-w", "5"])
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(target_os = "linux")]
fn ensure_rule_at_top(bin: &str, table: &str, chain: &str, rule: &[&str]) -> bool {
    let mut check_args = vec!["-t", table, "-C", chain];
    check_args.extend_from_slice(rule);
    if run_ipt(bin, &check_args) {
        return true;
    }
    let mut ins_args = vec!["-t", table, "-I", chain, "1"];
    ins_args.extend_from_slice(rule);
    run_ipt(bin, &ins_args)
}

#[cfg(target_os = "linux")]
fn delete_rule_all(bin: &str, table: &str, chain: &str, rule: &[&str]) {
    let mut del_args = vec!["-t", table, "-D", chain];
    del_args.extend_from_slice(rule);
    for _ in 0..64 {
        if !run_ipt(bin, &del_args) {
            break;
        }
    }
}

#[cfg(target_os = "linux")]
fn cleanup_table_family(bin: &str) {
    delete_rule_all(
        bin,
        "mangle",
        "PORTMASTER-INGEST-OUTPUT",
        &["-m", "mark", "--mark", ZAPRET_FWMARK, "-j", "ACCEPT"],
    );
    delete_rule_all(
        bin,
        "filter",
        "PORTMASTER-FILTER",
        &["-m", "mark", "--mark", ZAPRET_FWMARK, "-j", "ACCEPT"],
    );
    // Clean up legacy top-level OUTPUT bypass rules if present from earlier versions.
    delete_rule_all(
        bin,
        "mangle",
        "OUTPUT",
        &["-m", "mark", "--mark", ZAPRET_FWMARK, "-j", "ACCEPT"],
    );
    delete_rule_all(
        bin,
        "filter",
        "OUTPUT",
        &["-m", "mark", "--mark", ZAPRET_FWMARK, "-j", "ACCEPT"],
    );
    delete_rule_all(bin, "mangle", "POSTROUTING", &["-j", CHAIN_ZAPRET]);
    let _ = run_ipt(bin, &["-t", "mangle", "-F", CHAIN_ZAPRET]);
    let _ = run_ipt(bin, &["-t", "mangle", "-X", CHAIN_ZAPRET]);

    for slot in 0..MAX_ZAPRET_SLOTS {
        let mark_str = (ZAPRET_MARK_BASE + slot as u32).to_string();
        delete_rule_all(
            bin,
            "mangle",
            "PORTMASTER-INGEST-OUTPUT",
            &[
                "-m",
                "mark",
                "!",
                "--mark",
                "0",
                "-m",
                "connmark",
                "--mark",
                &mark_str,
                "-j",
                "RETURN",
            ],
        );
        delete_rule_all(
            bin,
            "filter",
            "PORTMASTER-FILTER",
            &["-m", "connmark", "--mark", &mark_str, "-j", "RETURN"],
        );
        delete_rule_all(
            bin,
            "filter",
            "PORTMASTER-FILTER",
            &["-m", "mark", "--mark", &mark_str, "-j", "CONNMARK", "--save-mark"],
        );
        delete_rule_all(
            bin,
            "filter",
            "PORTMASTER-FILTER",
            &["-m", "mark", "--mark", &mark_str, "-j", "RETURN"],
        );
    }
}

/// Removes all Zapret iptables/ip6tables chains and rules cleanly.
pub fn cleanup_iptables() {
    #[cfg(target_os = "linux")]
    {
        for bin in ["iptables", "ip6tables"] {
            cleanup_table_family(bin);
        }
    }
}

/// Installs Zapret NFQUEUE routing rules for each active slot `(slot, tcp_ports, udp_ports)`.
pub fn apply_slot_rules(slots: &[(u8, String, String)]) {
    #[cfg(target_os = "linux")]
    {
        cleanup_iptables();
        if slots.is_empty() {
            return;
        }
        for bin in ["iptables", "ip6tables"] {
            // 1. Create and link PORTMASTER-ZAPRET in mangle POSTROUTING.
            let _ = run_ipt(bin, &["-t", "mangle", "-N", CHAIN_ZAPRET]);
            let _ = run_ipt(bin, &["-t", "mangle", "-F", CHAIN_ZAPRET]);
            ensure_rule_at_top(bin, "mangle", "POSTROUTING", &["-j", CHAIN_ZAPRET]);

            // 2. Wire per-slot connmark bypass & NFQUEUE dispatch.
            for (slot, tcp_ports, udp_ports) in slots {
                let mark_str = (ZAPRET_MARK_BASE + u32::from(*slot)).to_string();
                let qnum_str = (ZAPRET_MARK_BASE + u32::from(*slot)).to_string();

                // Allow established Zapret-marked flows past Portmaster's NFQUEUE ingest & filter.
                ensure_rule_at_top(
                    bin,
                    "mangle",
                    "PORTMASTER-INGEST-OUTPUT",
                    &[
                        "-m",
                        "mark",
                        "!",
                        "--mark",
                        "0",
                        "-m",
                        "connmark",
                        "--mark",
                        &mark_str,
                        "-j",
                        "RETURN",
                    ],
                );
                ensure_rule_at_top(
                    bin,
                    "filter",
                    "PORTMASTER-FILTER",
                    &["-m", "connmark", "--mark", &mark_str, "-j", "RETURN"],
                );
                ensure_rule_at_top(
                    bin,
                    "filter",
                    "PORTMASTER-FILTER",
                    &["-m", "mark", "--mark", &mark_str, "-j", "RETURN"],
                );
                ensure_rule_at_top(
                    bin,
                    "filter",
                    "PORTMASTER-FILTER",
                    &["-m", "mark", "--mark", &mark_str, "-j", "CONNMARK", "--save-mark"],
                );

                for chunk in multiport_chunks(tcp_ports) {
                    let _ = run_ipt(
                        bin,
                        &[
                            "-t",
                            "mangle",
                            "-A",
                            CHAIN_ZAPRET,
                            "-p",
                            "tcp",
                            "-m",
                            "multiport",
                            "--dports",
                            &chunk,
                            "-m",
                            "mark",
                            "!",
                            "--mark",
                            ZAPRET_FWMARK,
                            "-m",
                            "connmark",
                            "--mark",
                            &mark_str,
                            "-m",
                            "connbytes",
                            "--connbytes",
                            "1:15",
                            "--connbytes-mode",
                            "packets",
                            "--connbytes-dir",
                            "original",
                            "-j",
                            "NFQUEUE",
                            "--queue-num",
                            &qnum_str,
                            "--queue-bypass",
                        ],
                    );
                }

                for chunk in multiport_chunks(udp_ports) {
                    let _ = run_ipt(
                        bin,
                        &[
                            "-t",
                            "mangle",
                            "-A",
                            CHAIN_ZAPRET,
                            "-p",
                            "udp",
                            "-m",
                            "multiport",
                            "--dports",
                            &chunk,
                            "-m",
                            "mark",
                            "!",
                            "--mark",
                            ZAPRET_FWMARK,
                            "-m",
                            "connmark",
                            "--mark",
                            &mark_str,
                            "-m",
                            "connbytes",
                            "--connbytes",
                            "1:15",
                            "--connbytes-mode",
                            "packets",
                            "--connbytes-dir",
                            "original",
                            "-j",
                            "NFQUEUE",
                            "--queue-num",
                            &qnum_str,
                            "--queue-bypass",
                        ],
                    );
                }
            }

            // 3. Ensure reinjected/fake packets marked with 0x40000000 sit at Rule #1 inside
            // Portmaster chains so ensure_jump_rules_at_top() never displaces them or leaks
            // 0x40000000 into CONNMARK --save-mark / --restore-mark.
            ensure_rule_at_top(
                bin,
                "mangle",
                "PORTMASTER-INGEST-OUTPUT",
                &["-m", "mark", "--mark", ZAPRET_FWMARK, "-j", "ACCEPT"],
            );
            ensure_rule_at_top(
                bin,
                "filter",
                "PORTMASTER-FILTER",
                &["-m", "mark", "--mark", ZAPRET_FWMARK, "-j", "ACCEPT"],
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = slots;
}

/// Temporarily routes Portmaster's own HTTPS/QUIC probe traffic (`mark 1709`) to the given
/// target IPs through `AUTOTUNE_QNUM` so auto-tuning does not disturb user applications.
/// Returns `false` when enabling failed; probes would then bypass the candidate.
pub fn set_autotune_probe_rules(target_ips: &[String], enable: bool) -> bool {
    set_probe_rules("PORTMASTER-ZAPRET-TUNE", AUTOTUNE_QNUM, target_ips, enable)
}

/// Routes Portmaster's own watchdog probes to the given IPs through the global slot 0
/// NFQUEUE so the live health check measures the active strategy instead of direct traffic.
pub fn set_watchdog_probe_rules(target_ips: &[String], enable: bool) -> bool {
    set_probe_rules("PORTMASTER-ZAPRET-WD", ZAPRET_MARK_BASE as u16, target_ips, enable)
}

fn set_probe_rules(chain: &str, qnum: u16, target_ips: &[String], enable: bool) -> bool {
    #[cfg(target_os = "linux")]
    {
        let qnum_str = qnum.to_string();
        let mut ok = true;
        if enable && target_ips.is_empty() {
            ok = false;
        }
        for bin in ["iptables", "ip6tables"] {
            let is_v6 = bin == "ip6tables";
            // Always clear any previous probe rules first.
            let _ = run_ipt(bin, &["-t", "mangle", "-F", chain]);
            delete_rule_all(bin, "mangle", "POSTROUTING", &["-j", chain]);
            if !enable {
                let _ = run_ipt(bin, &["-t", "mangle", "-X", chain]);
                continue;
            }
            let family_ips: Vec<&String> =
                target_ips.iter().filter(|ip| ip.contains(':') == is_v6).collect();
            if family_ips.is_empty() {
                continue;
            }
            let mut family_ok = ensure_rule_at_top(
                bin,
                "mangle",
                "PORTMASTER-INGEST-OUTPUT",
                &["-m", "mark", "--mark", ZAPRET_FWMARK, "-j", "ACCEPT"],
            );
            family_ok &= ensure_rule_at_top(
                bin,
                "filter",
                "PORTMASTER-FILTER",
                &["-m", "mark", "--mark", ZAPRET_FWMARK, "-j", "ACCEPT"],
            );
            let _ = run_ipt(bin, &["-t", "mangle", "-N", chain]);
            family_ok &= ensure_rule_at_top(bin, "mangle", "POSTROUTING", &["-j", chain]);
            for ip in family_ips {
                for proto in ["tcp", "udp"] {
                    family_ok &= run_ipt(
                        bin,
                        &[
                            "-t",
                            "mangle",
                            "-A",
                            chain,
                            "-d",
                            ip,
                            "-p",
                            proto,
                            "--dport",
                            "443",
                            "-m",
                            "mark",
                            "--mark",
                            PORTMASTER_MARK_ACCEPT_FINAL,
                            "-m",
                            "mark",
                            "!",
                            "--mark",
                            ZAPRET_FWMARK,
                            "-m",
                            "connbytes",
                            "--connbytes",
                            "1:15",
                            "--connbytes-mode",
                            "packets",
                            "--connbytes-dir",
                            "original",
                            "-j",
                            "NFQUEUE",
                            "--queue-num",
                            &qnum_str,
                            "--queue-bypass",
                        ],
                    );
                }
            }
            if !family_ok {
                tracing::warn!(bin, chain, "zapret: failed to install probe routing rules");
                ok = false;
            }
        }
        ok
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (chain, qnum, target_ips, enable);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_formats_multiport_chunks() {
        assert_eq!(multiport_chunks("80,443,19294-19344"), vec!["80,443,19294:19344"]);
        assert_eq!(
            multiport_chunks("80, 443, invalid, 1024-65535, 80"),
            vec!["80,443,1024:65535"]
        );
        let many = "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16";
        assert_eq!(multiport_chunks(many).len(), 2);
        assert!(multiport_chunks("0,70000,500-100,0-80").is_empty());
        assert_eq!(multiport_chunks("0,443,500-100,80-80"), vec!["443,80:80"]);
    }
}
