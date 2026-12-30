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
    "ya.ru",
    "vk.com",
    "max.ru",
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

/// Deterministic heavy-artillery escalation bank for stubborn TSPU/DPI networks.
/// Covers full fake-TTL sweeps (3..12), RU-whitelisted decoy SNIs, extreme
/// fragmentation, padding > MTU, DisOOB, MD5SIG, hostfakesplit, and syndata.
pub fn generate_heavy_artillery(
    flavor: ZapretFlavor,
    existing: &[ZapretProfile],
    smart_hostlist: Vec<String>,
) -> Vec<ZapretProfile> {
    let target_flavor = match flavor {
        ZapretFlavor::Flowseal => ZapretFlavor::Zapret2,
        other => other,
    };
    let mut seen: HashSet<String> = existing
        .iter()
        .map(|p| fingerprint(p.flavor, &p.args))
        .collect();
    let specs: Vec<(String, Vec<String>, &str, &str)> = match target_flavor {
        ZapretFlavor::Native => heavy_native_specs(),
        ZapretFlavor::ByeDpi => heavy_byedpi_specs(),
        ZapretFlavor::Zapret2 | ZapretFlavor::Flowseal => heavy_zapret2_specs(),
    };
    let mut out = Vec::new();
    for (idx, (label, args, tcp, udp)) in specs.into_iter().enumerate() {
        let fp = fingerprint(target_flavor, &args);
        if !seen.insert(fp.clone()) {
            continue;
        }
        out.push(ZapretProfile {
            id: format!("smart-{}-{fp}", target_flavor.as_str()),
            name: format!("Smart #{:02} · {label}", idx + 1),
            flavor: target_flavor,
            description: format!("Escalated {} strategy ({label})", target_flavor.as_str()),
            args,
            tcp_ports: tcp.to_string(),
            udp_ports: udp.to_string(),
            hostlist: smart_hostlist.clone(),
            game_filter: false,
            builtin: false,
            source_file: None,
            last_check: None,
        });
    }
    out
}

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn heavy_native_specs() -> Vec<(String, Vec<String>, &'static str, &'static str)> {
    const TCP: &str = "80,443,2053,2083,2087,2096,8443";
    const UDP: &str = "443,19294-19344,50000-65535";
    let mut list = Vec::new();
    // TTL ladder across 3..12 with RU-whitelisted & Google decoys.
    for (ttl, sni) in [
        (3, "ya.ru"),
        (4, "vk.com"),
        (5, "max.ru"),
        (7, "ya.ru"),
        (9, "www.google.com"),
        (11, "vk.com"),
    ] {
        list.push((
            format!("Fake TTL={ttl} ({sni}) + TLSRec"),
            sv(&[
                "--fake=midsld",
                &format!("--fake-ttl={ttl}"),
                &format!("--fake-sni={sni}"),
                "--fake-repeats=6",
                "--tlsrec=1,midsld",
                "--split=1,midsld",
                "--delay=2",
                "--http-mod",
                "--udp-fake=6",
                &format!("--udp-ttl={}", ttl.clamp(4, 10)),
            ]),
            TCP,
            UDP,
        ));
    }
    // Extreme micro-chunking + small MSS + small send buffer.
    list.push((
        "Micro-8B + MSS=64 + SndBuf=256".into(),
        sv(&[
            "--mss=64",
            "--sndbuf=256",
            "--tlsrec=chunk=8",
            "--split=1,9,17,25",
            "--delay=3",
            "--http-mod",
            "--udp-fake=8",
            "--udp-ttl=6",
        ]),
        TCP,
        UDP,
    ));
    // Heavy RFC 7685 TLS padding (>2400B) pushes SNI into 3rd TCP segment.
    list.push((
        "Mega-Pad 2400B + DisOOB + TLSRec".into(),
        sv(&[
            "--tls-pad=2400",
            "--disoob=midsld",
            "--disorder-ttl=2",
            "--tlsrec=1,host+1,midsld",
            "--split=1,midsld",
            "--delay=2",
            "--http-mod",
            "--udp-fake=8",
            "--udp-ttl=7",
        ]),
        TCP,
        UDP,
    ));
    // DisOOB TTL=1/3 at position 1.
    for ttl in [1u32, 3] {
        list.push((
            format!("DisOOB pos=1 TTL={ttl} + RandTLS"),
            sv(&[
                "--disoob=1",
                &format!("--disorder-ttl={ttl}"),
                "--tlsrec=rand",
                "--tlsrec-ver=rand",
                "--split=1,host+1,midsld",
                "--delay=2",
                "--http-mod",
                "--udp-fake=6",
                "--udp-ttl=7",
            ]),
            TCP,
            UDP,
        ));
    }
    if cfg!(target_os = "linux") {
        list.push((
            "MD5SIG Fake (ya.ru) + Pad 1800B".into(),
            sv(&[
                "--md5sig",
                "--fake=midsld",
                "--fake-sni=ya.ru",
                "--fake-repeats=6",
                "--tls-pad=1800",
                "--tlsrec=1,midsld",
                "--split=1,midsld",
                "--delay=2",
                "--http-mod",
                "--udp-fake=8",
                "--udp-ttl=6",
            ]),
            TCP,
            UDP,
        ));
    }
    // Deep self-adapting 9-stage cascade spanning TTLs 3..10 + Pad + MSS + DisOOB + MD5SIG (Linux).
    let mut deep_cascade = sv(&[
        "--fake=midsld", "--fake-ttl=4", "--fake-sni=ya.ru", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2", "--http-mod", "--udp-fake=6", "--udp-ttl=6",
        "--next",
        "--fake=midsld", "--fake-ttl=7", "--fake-sni=vk.com", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2", "--http-mod",
        "--next",
        "--fake=1", "--fake-ttl=10", "--fake-sni=max.ru", "--tlsrec=1,host+1,midsld", "--split=1,midsld", "--delay=2", "--http-mod",
        "--next",
        "--tls-pad=2400", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2", "--http-mod",
        "--next",
        "--disoob=midsld", "--disorder-ttl=2", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2", "--http-mod",
        "--next",
        "--mss=64", "--sndbuf=256", "--tlsrec=chunk=8", "--split=1,9,17", "--delay=3", "--http-mod",
        "--next",
        "--oob=1", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2", "--http-mod",
        "--next",
    ]);
    if cfg!(target_os = "linux") {
        deep_cascade.extend(sv(&[
            "--md5sig", "--fake=midsld", "--fake-sni=www.google.com", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2", "--http-mod",
            "--next",
        ]));
    }
    deep_cascade.extend(sv(&[
        "--tlsrec=chunk=16", "--tlsrec-ver=rand", "--split=1,21,42", "--delay=2", "--http-mod",
    ]));
    list.push(("Adaptive 9-Stage Deep Cascade".into(), deep_cascade, TCP, UDP));
    list
}

fn heavy_byedpi_specs() -> Vec<(String, Vec<String>, &'static str, &'static str)> {
    const TCP: &str = "80,443,2053,2083,2087,2096,8443";
    const UDP: &str = "443,19294-19344,50000-65535";
    let mut list = Vec::new();
    for (ttl, sni) in [
        (3, "ya.ru"),
        (5, "vk.com"),
        (7, "max.ru"),
        (9, "www.google.com"),
        (11, "ya.ru"),
    ] {
        list.push((
            format!("Fake t={ttl} ({sni}) + Disorder + TLSRec"),
            sv(&[
                "-T", "2", "-L", "3",
                "-K", "u", "-a", "6", "-t", &ttl.to_string(), "-l", "{DISCORD_UDP_FAKE}",
                "-A", "none",
                "-f-1", &format!("-t{ttl}"), "-n", sni, "-r1+s", "-d1", "-s1+s", "-a1",
                "-At,r,s",
                "-o1", "-r1+s", "-d3+s", "-a1",
            ]),
            TCP,
            UDP,
        ));
    }
    // Multi-stage ByeDPI mega-cascade with OOB + fake + disorder + micro-split.
    let mut cascade = sv(&[
        "-T", "2", "-L", "3",
        "-K", "u", "-a", "6", "-t", "7", "-l", "{DISCORD_UDP_FAKE}",
        "-A", "none",
        "-o1", "-r1+s", "-s1+s", "-d3+s", "-a1",
        "-At,r,s",
        "-f-1", "-t5", "-n", "ya.ru", "-r1+s", "-d1", "-a1",
        "-At,r,s",
        "-f-1", "-t8", "-n", "www.google.com", "-Qr", "-r1+s", "-a1",
        "-At,r,s",
        "-q1", "-r1+s", "-s1+s", "-d2+s", "-s5+s", "-d10+s", "-a1",
    ]);
    if cfg!(target_os = "linux") {
        cascade.extend(sv(&[
            "-At,r,s",
            "-n", "ya.ru", "-Qr", "-f1", "-d1+sm", "-s2+sm", "-S", "-a1",
        ]));
    }
    list.push(("ByeDPI 5-Stage Mega-Cascade".into(), cascade, TCP, UDP));
    list
}

fn heavy_zapret2_specs() -> Vec<(String, Vec<String>, &'static str, &'static str)> {
    const TCP: &str = "80,443";
    const UDP: &str = "443,19294-19344,50000-65535";
    let base = || {
        sv(&[
            "--lua-init=@{LUA}zapret-lib.lua",
            "--lua-init=@{LUA}zapret-antidpi.lua",
            "--blob=quic_google:@{FAKE}quic_initial_www_google_com.bin",
            "--blob=tls_google:@{FAKE}tls_clienthello_www_google_com.bin",
            "--blob=discord_fake:@{FAKE}discord-ip-discovery-with-port.bin",
            "--filter-tcp=80",
            "--payload=http_req",
            "--lua-desync=multisplit:pos=method+2",
            "--new",
            "--filter-tcp=443",
            "--payload=tls_client_hello",
        ])
    };
    let udp_tail = || {
        sv(&[
            "--new",
            "--filter-udp=443",
            "--payload=quic_initial",
            "--lua-desync=fake:blob=quic_google:repeats=8",
            "--new",
            "--filter-udp=19294-19344,50000-65535",
            "--filter-l7=discord,stun",
            "--payload=discord_ip_discovery,stun",
            "--lua-desync=fake:blob=discord_fake:repeats=6",
        ])
    };
    let mut list = Vec::new();
    // Explicit TTL ladder for ISPs where autottl/badsum fails.
    for ttl in [3u8, 5, 7, 9, 11] {
        let mut a = base();
        a.push(format!("--lua-desync=fake:blob=tls_google:ip_ttl={ttl}:ip6_ttl={ttl}:repeats=6"));
        a.push("--lua-desync=multidisorder:pos=1,midsld:ip_id=zero".to_string());
        a.extend(udp_tail());
        list.push((format!("Fake TTL={ttl} + multidisorder"), a, TCP, UDP));
    }
    // Verified zapret2 fake+tls_mod with RU decoy SNIs & Flowseal-proven seq/ack fooling.
    for (lbl, sni, fooling) in [
        ("fake(ya.ru,md5) + disorder", "ya.ru", "tcp_md5:tcp_seq=-10000"),
        ("fake(ya.ru,badsum) + disorder", "ya.ru", "badsum"),
        ("fake(vk.com,seq+ack) + disorder", "vk.com", "tcp_seq=-10000:tcp_ack=-66000:ip_id=zero"),
        ("fake(max.ru,autottl) + fakedsplit", "max.ru", "ip_autottl=-2,3-20:ip6_autottl=-2,3-20"),
    ] {
        let mut a = base();
        a.push(format!(
            "--lua-desync=fake:blob=fake_default_tls:{fooling}:repeats=6:tls_mod=rnd,dupsid,sni={sni}"
        ));
        a.push("--lua-desync=multidisorder:pos=1,midsld:ip_id=zero".to_string());
        a.extend(udp_tail());
        list.push((lbl.into(), a, TCP, UDP));
    }
    // Badsum + seqovl + fakeddisorder.
    {
        let mut a = base();
        a.push("--lua-desync=fake:blob=tls_google:badsum:tcp_seq=-10000:repeats=6".into());
        a.push("--lua-desync=fakeddisorder:pos=1,midsld:seqovl=681:seqovl_pattern=tls_google:ip_autottl=-2,3-20".into());
        a.extend(udp_tail());
        list.push(("badsum+seqovl+fakeddisorder".into(), a, TCP, UDP));
    }
    list
}

/// Mutates top partial winners (e.g. YouTube passed but Discord or 16KB failed)
/// by sweeping TTL, injecting TLS padding / MSS / seqovl, and swapping decoy SNIs.
pub fn mutate_partial_winners(
    partials: &[(ZapretProfile, bool, bool, bool)], // (profile, yt_ok, dc_ok, cap16k_ok)
    existing: &[ZapretProfile],
    generation: usize,
    seed: u32,
    smart_hostlist: Vec<String>,
) -> Vec<ZapretProfile> {
    let mut rng = SmallRng::seed_from_u64(u64::from(seed).wrapping_add((generation as u64) * 7919));
    let mut seen: HashSet<String> = existing
        .iter()
        .map(|p| fingerprint(p.flavor, &p.args))
        .collect();
    let mut out = Vec::new();

    for (base, _yt_ok, _dc_ok, cap16k_ok) in partials.iter().take(4) {
        let variants = mutate_one(base, *cap16k_ok, &mut rng);
        for (tag, args) in variants {
            let fp = fingerprint(base.flavor, &args);
            if !seen.insert(fp.clone()) {
                continue;
            }
            let mut mutated = base.clone();
            mutated.id = format!("mut-g{generation}-{}-{fp}", base.flavor.as_str());
            mutated.name = format!("Gen {generation} · {} ({tag})", base.name);
            mutated.description = format!("Evolved from {} ({tag})", base.id);
            mutated.args = args;
            if mutated.hostlist.is_empty() {
                mutated.hostlist = smart_hostlist.clone();
            }
            mutated.builtin = false;
            mutated.last_check = None;
            out.push(mutated);
            if out.len() >= 10 {
                return out;
            }
        }
    }
    out
}

fn mutate_one(
    base: &ZapretProfile,
    cap16k_ok: bool,
    rng: &mut SmallRng,
) -> Vec<(String, Vec<String>)> {
    let mut variants = Vec::new();
    match base.flavor {
        ZapretFlavor::Native => {
            // Variant 1: If 16KB cap failed, inject heavy TLS padding + MSS clamp.
            if !cap16k_ok {
                let mut a = base.args.clone();
                if !a.iter().any(|t| t.starts_with("--tls-pad=")) {
                    a.insert(0, "--tls-pad=2000".into());
                }
                if !a.iter().any(|t| t.starts_with("--mss=")) {
                    a.insert(0, "--mss=88".into());
                }
                variants.push(("pad2000+mss88".into(), a));
            }
            // Variant 2: Sweep fake-ttl / disorder-ttl by ±2 and rotate decoy SNI.
            for delta in [-2i32, 2] {
                let mut a = base.args.clone();
                let mut touched = false;
                for tok in &mut a {
                    if let Some(v) = tok.strip_prefix("--fake-ttl=").and_then(|s| s.parse::<i32>().ok()) {
                        let next = (v + delta).clamp(2, 14);
                        *tok = format!("--fake-ttl={next}");
                        touched = true;
                    } else if tok.starts_with("--fake-sni=") {
                        let sni = DECOY_SNIS[rng.random_range(0..DECOY_SNIS.len())];
                        *tok = format!("--fake-sni={sni}");
                        touched = true;
                    }
                }
                if !touched {
                    let ttl = (5 + delta).clamp(3, 12);
                    let sni = DECOY_SNIS[rng.random_range(0..DECOY_SNIS.len())];
                    a.insert(0, format!("--fake-sni={sni}"));
                    a.insert(0, format!("--fake-ttl={ttl}"));
                    a.insert(0, "--fake=midsld".into());
                }
                variants.push((format!("ttl{delta:+}"), a));
            }
        }
        ZapretFlavor::ByeDpi => {
            // Variant 1: Add/shift fake TTL + RU decoy SNI.
            for ttl in [4u8, 8] {
                let mut a = base.args.clone();
                let sni = DECOY_SNIS[rng.random_range(0..DECOY_SNIS.len())];
                a.extend(["-At,r,s".into(), "-f-1".into(), format!("-t{ttl}"), "-n".into(), sni.into(), "-r1+s".into(), "-d1".into(), "-a1".into()]);
                variants.push((format!("+fake-t{ttl}"), a));
            }
        }
        ZapretFlavor::Zapret2 | ZapretFlavor::Flowseal => {
            // Variant 1: Swap autottl / explicit TTL / badsum.
            for (tag, repl) in [("ttl5", "ip_ttl=5:ip6_ttl=5"), ("badsum", "badsum")] {
                let mut a = base.args.clone();
                for tok in &mut a {
                    if tok.starts_with("--lua-desync=fake:") && tok.contains("tls_google") {
                        *tok = format!("--lua-desync=fake:blob=tls_google:{repl}:repeats=6");
                    }
                }
                variants.push((tag.into(), a));
            }
        }
    }
    variants
}

/// Synthesizes a single combined strategy when one candidate cracked YouTube
/// and a different candidate cracked Discord.
pub fn synthesize_hybrid(
    best_yt: &ZapretProfile,
    best_dc: &ZapretProfile,
    smart_hostlist: Vec<String>,
) -> Option<ZapretProfile> {
    if best_yt.id == best_dc.id {
        return None;
    }
    match (best_yt.flavor, best_dc.flavor) {
        (ZapretFlavor::Native, ZapretFlavor::Native) => {
            let mut args = best_yt.args.clone();
            args.push("--next".to_string());
            args.extend(best_dc.args.clone());
            let fp = fingerprint(ZapretFlavor::Native, &args);
            Some(ZapretProfile {
                id: format!("hybrid-native-{fp}"),
                name: format!("Hybrid YT+DC ({} + {})", best_yt.name, best_dc.name),
                flavor: ZapretFlavor::Native,
                description: "Auto-synthesized sticky-cached cascade combining YouTube & Discord winners".into(),
                args,
                tcp_ports: "80,443,2053,2083,2087,2096,8443".into(),
                udp_ports: "443,19294-19344,50000-65535".into(),
                hostlist: smart_hostlist,
                game_filter: false,
                builtin: false,
                source_file: None,
                last_check: None,
            })
        }
        (ZapretFlavor::ByeDpi, ZapretFlavor::ByeDpi) => {
            let mut args = best_yt.args.clone();
            args.push("-At,r,s".to_string());
            // Strip leading global flags (-T/-L) and any leading UDP group (-K u ... -A none)
            // from best_dc so we only append its TCP desync chain after -At,r,s.
            let dc_tcp_start = {
                let mut i = 0;
                let toks = &best_dc.args;
                while i < toks.len() {
                    match toks[i].as_str() {
                        "-T" | "-L" => i += 2,
                        "-K" if toks.get(i + 1).is_some_and(|v| v == "u") => {
                            i += 2;
                            while i < toks.len() {
                                if toks[i] == "-A" {
                                    i += 2;
                                    break;
                                }
                                if toks[i].starts_with("-A") {
                                    i += 1;
                                    break;
                                }
                                i += 1;
                            }
                        }
                        _ => break,
                    }
                }
                i
            };
            if dc_tcp_start >= best_dc.args.len() {
                return None;
            }
            args.extend(best_dc.args[dc_tcp_start..].iter().cloned());
            crate::ensure_byedpi_discord_udp_group(&mut args);
            let fp = fingerprint(ZapretFlavor::ByeDpi, &args);
            Some(ZapretProfile {
                id: format!("hybrid-byedpi-{fp}"),
                name: format!("Hybrid YT+DC ({} + {})", best_yt.name, best_dc.name),
                flavor: ZapretFlavor::ByeDpi,
                description: "Auto-synthesized ByeDPI fallback chain combining YouTube & Discord winners".into(),
                args,
                tcp_ports: "80,443,2053,2083,2087,2096,8443".into(),
                udp_ports: "443,19294-19344,50000-65535".into(),
                hostlist: smart_hostlist,
                game_filter: false,
                builtin: false,
                source_file: None,
                last_check: None,
            })
        }
        (ZapretFlavor::Zapret2 | ZapretFlavor::Flowseal, ZapretFlavor::Zapret2 | ZapretFlavor::Flowseal) => {
            let mut args = Vec::new();
            let mut push_preamble = |p: &ZapretProfile| {
                for tok in &p.args {
                    if tok.starts_with("--filter-") || tok == "--new" {
                        break;
                    }
                    if !args.contains(tok) {
                        args.push(tok.clone());
                    }
                }
            };
            // Merge lua-init and blob declarations from both winners so no blob ref is missing.
            push_preamble(best_yt);
            push_preamble(best_dc);
            if !args.iter().any(|t| t.starts_with("--blob=quic_google:")) {
                args.push("--blob=quic_google:@{FAKE}quic_initial_www_google_com.bin".into());
            }
            if !args.iter().any(|t| t.starts_with("--blob=discord_fake:")) {
                args.push("--blob=discord_fake:@{FAKE}discord-ip-discovery-with-port.bin".into());
            }
            let extract_443 = |p: &ZapretProfile| -> Vec<String> {
                p.args
                    .split(|a| a == "--new")
                    .find(|sec| {
                        sec.iter().any(|a| a.starts_with("--filter-tcp=") && a.contains("443"))
                            && sec.iter().any(|a| a.starts_with("--lua-desync="))
                    })
                    .map(|s| {
                        s.iter()
                            .filter(|a| !a.starts_with("--hostlist"))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let yt_sec = extract_443(best_yt);
            let dc_sec = extract_443(best_dc);
            if yt_sec.is_empty() || dc_sec.is_empty() {
                return None;
            }
            args.extend(yt_sec);
            args.push("--hostlist-domains=youtube.com,youtu.be,googlevideo.com,ytimg.com,ggpht.com".into());
            args.push("--new".into());
            args.extend(dc_sec);
            args.push("--hostlist-domains=discord.com,discordapp.com,discordapp.net,discord.gg,discord.media".into());
            args.extend(sv(&[
                "--new",
                "--filter-udp=443",
                "--payload=quic_initial",
                "--lua-desync=fake:blob=quic_google:repeats=6",
                "--new",
                "--filter-udp=19294-19344,50000-65535",
                "--filter-l7=discord,stun",
                "--payload=discord_ip_discovery,stun",
                "--lua-desync=fake:blob=discord_fake:repeats=6",
            ]));
            let fp = fingerprint(ZapretFlavor::Zapret2, &args);
            Some(ZapretProfile {
                id: format!("hybrid-zapret2-{fp}"),
                name: format!("Hybrid YT+DC ({} + {})", best_yt.name, best_dc.name),
                flavor: ZapretFlavor::Zapret2,
                description: "Auto-synthesized domain-split Zapret2 strategy combining YouTube & Discord winners".into(),
                args,
                tcp_ports: "80,443".into(),
                udp_ports: "443,19294-19344,50000-65535".into(),
                hostlist: smart_hostlist,
                game_filter: false,
                builtin: false,
                source_file: None,
                last_check: None,
            })
        }
        _ => None,
    }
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

    #[test]
    fn heavy_artillery_and_hybrid_synthesis_produce_valid_strategies() {
        for flavor in [ZapretFlavor::Native, ZapretFlavor::ByeDpi, ZapretFlavor::Zapret2] {
            let heavy = generate_heavy_artillery(flavor, &[], vec![]);
            assert!(!heavy.is_empty());
            if flavor == ZapretFlavor::Native {
                for p in &heavy {
                    let cfg = crate::native_dpi::NativeDpiConfig::from_args(&p.args, vec![], vec![]);
                    assert!(!cfg.groups.is_empty(), "invalid native config in {}", p.name);
                }
            }
            if heavy.len() >= 2 {
                let hyb = synthesize_hybrid(&heavy[0], &heavy[1], vec![]).expect("hybrid");
                assert!(hyb.id.starts_with("hybrid-"));
                if flavor == ZapretFlavor::ByeDpi {
                    // Must not inject a second "-A none" after "-At,r,s" which would block the DC chain.
                    let first_fallback = hyb.args.iter().position(|a| a == "-At,r,s").unwrap();
                    assert!(
                        !hyb.args[first_fallback..].iter().any(|a| a == "{DISCORD_UDP_FAKE}"),
                        "UDP fake group leaked into ByeDPI TCP hybrid chain: {:?}",
                        hyb.args
                    );
                }
                if flavor == ZapretFlavor::Zapret2 {
                    assert!(hyb.args.iter().any(|a| a.starts_with("--blob=quic_google:")));
                    assert!(hyb.args.iter().any(|a| a.starts_with("--blob=discord_fake:")));
                }
            }
        }
    }
}
