//! Seeded exploration of typed strategy parameters. Only the argument values
//! below are varied. A candidate never inherits ports or files from a donor.
use std::collections::HashSet;

use rand::{rngs::SmallRng, Rng, SeedableRng};
use sha2::{Digest, Sha256};

use crate::model::{AutoTuneCandidateResult, ZapretFlavor, ZapretProfile};

pub const GENERATIONS: usize = 2;
pub const BATCH: usize = 6;

pub struct Search {
    rng: SmallRng,
    seen: HashSet<String>,
}

fn fingerprint(p: &ZapretProfile) -> String {
    let encoded = serde_json::to_vec(&(p.flavor, &p.args, &p.tcp_ports, &p.udp_ports, &p.hostlist))
        .expect("strategy values serialize");
    hex::encode(&Sha256::digest(encoded)[..12])
}

impl Search {
    pub fn new(seed: u32, profiles: &[ZapretProfile]) -> Self {
        Self {
            rng: SmallRng::seed_from_u64(seed.into()),
            seen: profiles.iter().map(fingerprint).collect(),
        }
    }

    pub fn generate(
        &mut self,
        ranked: &[AutoTuneCandidateResult],
        generation: usize,
    ) -> Vec<ZapretProfile> {
        let parents: Vec<_> = ranked
            .iter()
            .filter_map(|r| r.profile.as_ref())
            .filter(|p| {
                p.builtin || p.id.starts_with("byedpi-tune-") || p.id.starts_with("evolved-")
            })
            .take(5)
            .collect();
        if parents.is_empty() {
            return Vec::new();
        }
        let mut batch = Vec::new();
        for _ in 0..BATCH * 16 {
            let parent = parents[self.rng.random_range(0..parents.len())];
            let mut p = parent.clone();
            if p.flavor == ZapretFlavor::ByeDpi {
                mutate_byedpi(&mut p.args, &mut self.rng);
            } else {
                mutate_native(&mut p.args, &mut self.rng);
            }
            let key = fingerprint(&p);
            if !self.seen.insert(key.clone()) {
                continue;
            }
            p.id = format!("evolved-{}-{key}", p.flavor.as_str());
            p.name = format!("G{generation} · {} · {}", parent.name, &key[..5]);
            p.description = format!("Generated from {} (generation {generation})", parent.id);
            p.source_file = None;
            p.builtin = false;
            batch.push(p);
            if batch.len() == BATCH {
                break;
            }
        }
        batch
    }
}

fn mutate_byedpi(args: &mut [String], rng: &mut SmallRng) {
    // Both the compact Android bank and the two-argument form of built-ins.
    // Avoid modifying UDP fake groups, bind options, host filters and paths.
    let mut changes = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if !["-s", "-d", "-o", "-r"]
            .iter()
            .any(|prefix| arg.starts_with(prefix))
        {
            continue;
        }
        let (index, prefix, value) = if arg.len() == 2 {
            let Some(value) = args.get(i + 1) else {
                continue;
            };
            (i + 1, "", value.as_str())
        } else {
            (i, &arg[..2], &arg[2..])
        };
        if value.trim_end_matches("+s").parse::<i16>().is_ok() {
            changes.push((index, prefix.to_owned()));
        }
    }
    let positions = ["1", "2", "3", "5", "1+s", "2+s", "3+s", "5+s", "8+s"];
    for _ in 0..changes.len().min(2) {
        let (index, prefix) = changes.swap_remove(rng.random_range(0..changes.len()));
        args[index] = format!(
            "{prefix}{}",
            positions[rng.random_range(0..positions.len())]
        );
    }
}

fn mutate_native(args: &mut [String], rng: &mut SmallRng) {
    // Preserve section order, Lua actions, imports, blobs, IP sets and UDP.
    let positions = [
        "1",
        "2",
        "1,3",
        "1,midsld",
        "1,sld+1",
        "2,midsld",
        "1,midsld-1",
        "1,midsld,endhost-1",
    ];
    for section in args.split_mut(|a| a == "--new" || a.starts_with("--new=")) {
        let (tcp, _) = crate::extract_ports_from_args(section);
        if !crate::port_matches_ranges(&crate::parse_port_ranges(&tcp), 443) {
            continue;
        }
        for arg in section {
            let Some(action) = arg.strip_prefix("--lua-desync=") else {
                continue;
            };
            if !matches!(
                action.split(':').next(),
                Some("multisplit" | "multidisorder" | "fakedsplit" | "fakeddisorder")
            ) {
                continue;
            }
            let mut fields: Vec<_> = arg.split(':').map(str::to_owned).collect();
            if let Some(pos) = fields.iter_mut().find(|v| v.starts_with("pos=")) {
                *pos = format!("pos={}", positions[rng.random_range(0..positions.len())]);
                *arg = fields.join(":");
            }
        }
    }
}
