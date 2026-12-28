//! Smart strategy generator for Native Rust DPI, ByeDPI, and Zapret v2.
//!
//! Unlike blind single-parameter mutation, this generator synthesizes complete,
//! syntactically valid strategy combinations across TLS record splitting, TCP
//! segmentation, TTL-limited fakes, decoy SNIs, and desync actions.

use std::collections::HashSet;

use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};
use sha2::{Digest, Sha256};

use crate::model::{ZapretFlavor, ZapretProfile};

pub const GENERATED_BATCH_SIZE: usize = 12;

const DECOY_SNIS: &[&str] = &[
    "www.google.com",
    "cloudflare.com",
    "www.microsoft.com",
    "dl.google.com",
];

fn fingerprint(flavor: ZapretFlavor, args: &[String]) -> String {
    let encoded = serde_json::to_vec(&(flavor, args)).unwrap_or_default();
    hex::encode(&Sha256::digest(encoded)[..8])
}

/// Generates up to `count` unique, syntactically valid strategies for `flavor`
/// that are not already present in `existing`.
pub fn generate_strategies(
    flavor: ZapretFlavor,
    existing: &[ZapretProfile],
    seed: u32,
    count: usize,
    smart_hostlist: Vec<String>,
) -> Vec<ZapretProfile> {
    let mut rng = SmallRng::seed_from_u64(seed.into());
    let mut seen: HashSet<String> = existing
        .iter()
        .map(|p| fingerprint(p.flavor, &p.args))
        .collect();

    let target_flavor = match flavor {
        ZapretFlavor::Flowseal => ZapretFlavor::Zapret2,
        other => other,
    };

    let mut out = Vec::with_capacity(count);
    for _ in 0..(count * 16) {
        if out.len() >= count {
            break;
        }
        let (label, args, tcp_ports, udp_ports) = match target_flavor {
            ZapretFlavor::Native => gen_native(&mut rng),
            ZapretFlavor::ByeDpi => gen_byedpi(&mut rng),
            ZapretFlavor::Zapret2 | ZapretFlavor::Flowseal => gen_zapret2(&mut rng),
        };
        let fp = fingerprint(target_flavor, &args);
        if !seen.insert(fp.clone()) {
            continue;
        }
        let num = out.len() + 1;
        out.push(ZapretProfile {
            id: format!("gen-{}-{fp}", target_flavor.as_str()),
            name: format!("Gen #{num:02} · {label}"),
            flavor: target_flavor,
            description: format!("Auto-generated {} strategy (seed {seed})", target_flavor.as_str()),
            args,
            tcp_ports,
            udp_ports,
            hostlist: smart_hostlist.clone(),
            game_filter: false,
            builtin: false,
            source_file: None,
            last_check: None,
        });
    }
    out
}

fn gen_native(rng: &mut SmallRng) -> (String, Vec<String>, String, String) {
    let tlsrec_modes = [
        "--tlsrec=1,midsld",
        "--tlsrec=1,host+1,midsld",
        "--tlsrec=rand",
        "--tlsrec=chunk=12",
        "--tlsrec=chunk=16",
        "--tlsrec=chunk=24",
    ];
    let split_modes = [
        "--split=1,midsld",
        "--split=1,host+1,midsld",
        "--split=1,midsld,endhost-1",
        "--split=1,21,42",
    ];
    let fake_snis = ["www.google.com", "ya.ru", "max.ru", "vk.com"];
    let positions = ["1", "midsld"];
    let pads: [Option<usize>; 5] = [None, None, Some(1400), Some(1600), Some(2000)];
    let vers: [Option<&str>; 4] = [None, Some("0301"), Some("0303"), Some("rand")];
    let delays = [1u64, 2, 3, 4];

    let tlsrec = tlsrec_modes[rng.random_range(0..tlsrec_modes.len())];
    let split = split_modes[rng.random_range(0..split_modes.len())];
    let pad = pads[rng.random_range(0..pads.len())];
    let ver = vers[rng.random_range(0..vers.len())];
    let delay = delays[rng.random_range(0..delays.len())];

    let mut args = Vec::new();
    let mut parts = Vec::new();

    // Pick one mutually exclusive primary L4 desync mode so TTL/fake/disorder flags never conflict.
    match rng.random_range(0..7usize) {
        0 => {
            // True userspace fake ClientHello with low TTL
            let pos = positions[rng.random_range(0..positions.len())];
            let ttl = [4u32, 5, 6, 7, 8][rng.random_range(0..5)];
            let sni = fake_snis[rng.random_range(0..fake_snis.len())];
            args.push(format!("--fake={pos}"));
            args.push(format!("--fake-ttl={ttl}"));
            args.push(format!("--fake-sni={sni}"));
            parts.push(format!("fake({pos},ttl={ttl})"));
        }
        1 => {
            // Linux TCP_MD5SIG fake (falls back to low-TTL fake on Windows)
            let pos = positions[rng.random_range(0..positions.len())];
            let sni = fake_snis[rng.random_range(0..fake_snis.len())];
            if cfg!(target_os = "linux") {
                args.push("--md5sig".to_string());
                args.push(format!("--fake={pos}"));
                args.push(format!("--fake-sni={sni}"));
                parts.push(format!("md5sig+fake({pos})"));
            } else {
                args.push(format!("--fake={pos}"));
                args.push("--fake-ttl=5".to_string());
                args.push(format!("--fake-sni={sni}"));
                parts.push(format!("fake({pos},ttl=5)"));
            }
        }
        2 => {
            // DisOOB: low-TTL disorder + MSG_OOB on the same chunk
            let pos = positions[rng.random_range(0..positions.len())];
            let ttl = [1u32, 2, 3][rng.random_range(0..3)];
            args.push(format!("--disoob={pos}"));
            args.push(format!("--disorder-ttl={ttl}"));
            parts.push(format!("disoob({pos},ttl={ttl})"));
        }
        3 => {
            // Pure TCP OOB urgent byte
            let pos = positions[rng.random_range(0..positions.len())];
            args.push(format!("--oob={pos}"));
            parts.push(format!("oob={pos}"));
        }
        4 => {
            // MSS clamp + small send buffer
            let mss = [88u32, 108, 128][rng.random_range(0..3)];
            args.push(format!("--mss={mss}"));
            args.push("--sndbuf=512".to_string());
            parts.push(format!("mss={mss}"));
        }
        5 => {
            // Classic low-TTL TCP disorder
            let ttl = [1u32, 2, 3][rng.random_range(0..3)];
            args.push(format!("--disorder-ttl={ttl}"));
            parts.push(format!("disorder(ttl={ttl})"));
        }
        _ => {
            // Pure TLSRec + Split (+ optional padding)
        }
    }

    if let Some(p) = pad {
        args.push(format!("--tls-pad={p}"));
        parts.push(format!("pad={p}"));
    }
    args.push(tlsrec.to_string());
    if let Some(v) = ver {
        args.push(format!("--tlsrec-ver={v}"));
    }
    args.push(split.to_string());
    args.push(format!("--delay={delay}"));
    args.push("--http-mod".to_string());
    args.push("--udp-fake=6".to_string());
    args.push(format!("--udp-ttl={}", rng.random_range(5..=8)));

    parts.push(tlsrec.trim_start_matches("--").to_string());
    parts.push(format!("d={delay}ms"));

    (
        parts.join(" + "),
        args,
        "80,443,2053,2083,2087,2096,8443".to_string(),
        "443,19294-19344,50000-65535".to_string(),
    )
}

fn gen_byedpi(rng: &mut SmallRng) -> (String, Vec<String>, String, String) {
    let split_flags = ["-s", "-d", "-o", "-q"];
    let positions = ["1", "2", "1+s", "2+s", "3+s", "5+s"];
    let tlsrec_pos = ["1+s", "2+s", "3+s", "5+s"];
    let ttls: [Option<u8>; 5] = [None, Some(5), Some(6), Some(8), Some(10)];

    let f1 = split_flags[rng.random_range(0..split_flags.len())];
    let p1 = positions[rng.random_range(0..positions.len())];
    let f2 = split_flags[rng.random_range(0..split_flags.len())];
    let p2 = positions[rng.random_range(0..positions.len())];
    let rpos = tlsrec_pos[rng.random_range(0..tlsrec_pos.len())];
    let ttl = ttls[rng.random_range(0..ttls.len())];
    let sni = DECOY_SNIS[rng.random_range(0..DECOY_SNIS.len())];
    let auto_n = rng.random_range(1..=3);

    let mut args: Vec<String> = [
        "-T", "2", "-L", "3",
        "-K", "u", "-a", "6", "-t", "8", "-l", "{DISCORD_UDP_FAKE}",
        "-A", "none",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let mut label = format!("{f1}{p1} {f2}{p2} -r{rpos}");
    args.push(format!("{f1}{p1}"));
    if f2 != f1 || p2 != p1 {
        args.push(format!("{f2}{p2}"));
    }
    args.push(format!("-r{rpos}"));
    if let Some(t) = ttl {
        args.extend([
            "-f-1".into(),
            format!("-t{t}"),
            "-n".into(),
            sni.into(),
        ]);
        label.push_str(&format!(" fake(t{t})"));
    }
    if rng.random_bool(0.5) {
        args.push("-Mh,d".into());
    }
    args.push(format!("-a{auto_n}"));

    (
        label,
        args,
        "80,443,2053,2083,2087,2096,8443".to_string(),
        "443,19294-19344,50000-65535".to_string(),
    )
}

fn gen_zapret2(rng: &mut SmallRng) -> (String, Vec<String>, String, String) {
    let actions = ["multisplit", "multidisorder", "fakedsplit", "fakeddisorder"];
    let positions = [
        "1,midsld",
        "1,sld+1",
        "2,midsld",
        "1,midsld,endhost-1",
        "1:seqovl=681:seqovl_pattern=tls_google",
    ];
    let fake_modes = [
        ("md5", "tcp_md5:tcp_seq=-10000"),
        ("autottl", "ip_autottl=-2,3-20:ip6_autottl=-2,3-20"),
        ("badsum", "badsum"),
        ("none", ""),
    ];
    let repeats = [4u8, 6, 8];

    let action = actions[rng.random_range(0..actions.len())];
    let pos = positions[rng.random_range(0..positions.len())];
    let (fake_lbl, fake_opt) = fake_modes[rng.random_range(0..fake_modes.len())];
    let rep = repeats[rng.random_range(0..repeats.len())];

    let mut args = vec![
        "--lua-init=@{LUA}zapret-lib.lua".to_string(),
        "--lua-init=@{LUA}zapret-antidpi.lua".to_string(),
        "--blob=quic_google:@{FAKE}quic_initial_www_google_com.bin".to_string(),
        "--blob=tls_google:@{FAKE}tls_clienthello_www_google_com.bin".to_string(),
        "--blob=discord_fake:@{FAKE}discord-ip-discovery-with-port.bin".to_string(),
        "--filter-tcp=80".to_string(),
        "--payload=http_req".to_string(),
        "--lua-desync=multisplit:pos=method+2".to_string(),
        "--new".to_string(),
        "--filter-tcp=443".to_string(),
        "--payload=tls_client_hello".to_string(),
    ];

    if !fake_opt.is_empty() {
        args.push(format!(
            "--lua-desync=fake:blob=tls_google:{fake_opt}:repeats={rep}"
        ));
    }
    let desync = if action.starts_with("faked") && fake_lbl == "autottl" {
        format!("--lua-desync={action}:ip_autottl=-2,3-20:pos={pos}")
    } else {
        format!("--lua-desync={action}:pos={pos}:ip_id=zero")
    };
    args.push(desync);

    args.extend([
        "--new".to_string(),
        "--filter-udp=443".to_string(),
        "--payload=quic_initial".to_string(),
        format!("--lua-desync=fake:blob=quic_google:repeats={rep}"),
        "--new".to_string(),
        "--filter-udp=19294-19344,50000-65535".to_string(),
        "--filter-l7=discord,stun".to_string(),
        "--payload=discord_ip_discovery,stun".to_string(),
        "--lua-desync=fake:blob=discord_fake:repeats=6".to_string(),
    ]);

    let label = if fake_lbl == "none" {
        format!("{action}({pos})")
    } else {
        format!("fake({fake_lbl}) + {action}")
    };

    (
        label,
        args,
        "80,443".to_string(),
        "443,19294-19344,50000-65535".to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_unique_reproducible_batches_for_all_engines() {
        for flavor in [ZapretFlavor::Native, ZapretFlavor::ByeDpi, ZapretFlavor::Zapret2] {
            let a = generate_strategies(flavor, &[], 42, GENERATED_BATCH_SIZE, vec![]);
            let b = generate_strategies(flavor, &[], 42, GENERATED_BATCH_SIZE, vec![]);
            assert_eq!(a, b);
            assert_eq!(a.len(), GENERATED_BATCH_SIZE);
            let ids: HashSet<_> = a.iter().map(|p| p.id.as_str()).collect();
            assert_eq!(ids.len(), GENERATED_BATCH_SIZE);
            for p in &a {
                assert_eq!(p.flavor, flavor);
                assert!(!p.args.is_empty());
                assert!(p.id.starts_with("gen-"));
                assert!(!p.builtin);
                if flavor == ZapretFlavor::Native {
                    let cfg = crate::native_dpi::NativeDpiConfig::from_args(&p.args, vec![], vec![]);
                    assert!(!cfg.groups.is_empty());
                }
            }
        }
    }
}
