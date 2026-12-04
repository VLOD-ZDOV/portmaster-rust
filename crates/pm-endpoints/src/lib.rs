//! Port of Go `service/profile/endpoints`: parsing and matching of endpoint
//! rules such as `+ example.com`, `- 10.0.0.0/8 TCP/22` or `- L:TRAC,MAL`.

mod endpoint;
mod matchers;
mod reason;

use std::fmt;

use pm_intel::Entity;

pub use endpoint::{parse_endpoint, DomainMatchType, Endpoint, EndpointKind, IpNet};
pub use reason::Reason;

/// Marks an option as an endpoint list option (UI display hint).
pub const DISPLAY_HINT_ENDPOINT_LIST: &str = "endpoint list";

/// Annotation for the names the UI shows for endpoint list verdicts.
pub const ENDPOINT_LIST_VERDICT_NAMES_ANNOTATION: &str =
    "safing/portmaster:ui:endpoint-list:verdict-names";

/// Regex the UI and config use to sanity check endpoint list entries.
pub const LIST_ENTRY_VALIDATION_REGEX: &str = concat!(
    r"^(\+|\-) ",
    r"(! +)?",
    r"[A-z0-9\.:\-*/]+",
    r"( ",
    r"[A-z0-9*]+",
    r"(/[A-z0-9]+(\-[A-z0-9]+)?)?",
    r")?",
    r"( +#.*)?",
);

/// Result of matching an entity against an endpoint rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum EpResult {
    NoMatch = 0,
    MatchError = 1,
    Denied = 2,
    Permitted = 3,
}

impl EpResult {
    /// Returns whether the result decides the connection.
    pub fn is_decision(self) -> bool {
        matches!(
            self,
            EpResult::Denied | EpResult::Permitted | EpResult::MatchError
        )
    }
}

impl fmt::Display for EpResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            EpResult::NoMatch => "No Match",
            EpResult::MatchError => "Match Error",
            EpResult::Denied => "Denied",
            EpResult::Permitted => "Permitted",
        })
    }
}

/// Error returned for invalid endpoint definitions; the text matches Go.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

/// A list of endpoint rules, evaluated in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Endpoints(pub Vec<Endpoint>);

/// Parses a list of rules like Go `ParseEndpoints`: invalid entries are
/// skipped, and the error reports their count and the first one.
pub fn parse_endpoints<S: AsRef<str>>(entries: &[S]) -> (Endpoints, Option<Error>) {
    let mut endpoints = Vec::with_capacity(entries.len());
    let mut first_err = None;
    let mut err_count = 0usize;
    for entry in entries {
        match parse_endpoint(entry.as_ref()) {
            Ok(ep) => endpoints.push(ep),
            Err(err) => {
                err_count += 1;
                first_err.get_or_insert(err);
            }
        }
    }
    let err = first_err.map(|first| {
        Error(format!(
            "encountered {err_count} errors, first was: {first}"
        ))
    });
    (Endpoints(endpoints), err)
}

/// Validates an endpoint list config value, like Go
/// `ValidateEndpointListConfigOption`.
pub fn validate_endpoint_list<S: AsRef<str>>(entries: &[S]) -> Result<(), Error> {
    match parse_endpoints(entries).1 {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

impl Endpoints {
    /// Returns whether any rule is set.
    pub fn is_set(&self) -> bool {
        !self.0.is_empty()
    }

    /// Returns the result of the first rule that matches the entity.
    pub fn match_entity(&self, entity: &mut Entity) -> (EpResult, Option<Reason>) {
        for ep in &self.0 {
            let (result, reason) = ep.matches(entity);
            if result != EpResult::NoMatch {
                return (result, reason);
            }
        }
        (EpResult::NoMatch, None)
    }

    /// Returns whether the first matching rule explicitly permits `entity` via a
    /// narrow, specific endpoint (exact/zone domain with a parent label, single IP,
    /// or small CIDR >= /24 IPv4 / >= /64 IPv6), rejecting broad/wildcard/scope rules.
    pub fn match_specific_permit(&self, entity: &mut Entity) -> bool {
        for ep in &self.0 {
            let (result, _) = ep.matches(entity);
            if result != EpResult::NoMatch {
                return result == EpResult::Permitted && is_specific_endpoint_kind(&ep.kind);
            }
        }
        false
    }

    /// Evaluates every rule against all entities before moving on to the
    /// next rule, like Go `MatchMulti`.
    pub fn match_multi(&self, entities: &mut [&mut Entity]) -> (EpResult, Option<Reason>) {
        for ep in &self.0 {
            for entity in entities.iter_mut() {
                let (result, reason) = ep.matches(entity);
                if result != EpResult::NoMatch {
                    return (result, reason);
                }
            }
        }
        (EpResult::NoMatch, None)
    }
}

impl fmt::Display for Endpoints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        for (i, ep) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{ep}")?;
        }
        f.write_str("]")
    }
}

fn is_specific_endpoint_kind(kind: &EndpointKind) -> bool {
    match kind {
        EndpointKind::Ip(_) => true,
        EndpointKind::IpRange(net) => {
            (net.network.is_ipv4() && net.prefix >= 24)
                || (net.network.is_ipv6() && net.prefix >= 64)
        }
        EndpointKind::Domain {
            match_type: DomainMatchType::Exact,
            ..
        } => true,
        EndpointKind::Domain {
            match_type: DomainMatchType::Zone,
            domain,
            ..
        } => domain.trim_matches('.').contains('.'),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use pm_database::Databases;
    use pm_intel::{Entity, FilterLists, StaticLocations};

    fn test_entity(domain: &str, ip: &str) -> Entity {
        let dbs = Arc::new(Databases::without_disk());
        let mut e = Entity::new(
            Arc::new(FilterLists::new(pm_intel::cache_interface(&dbs))),
            Arc::new(StaticLocations::new()),
        );
        e.domain = domain.to_string();
        e.ip = Some(ip.parse().unwrap());
        e
    }

    #[test]
    fn match_specific_permit_rejects_broad_rules_and_allows_specific_ones() {
        let make = |rules: &[&str]| -> Endpoints {
            let eps = rules
                .iter()
                .map(|r| parse_endpoint(r).unwrap())
                .collect();
            Endpoints(eps)
        };

        // Specific rules pass.
        assert!(make(&["+ example.com"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
        assert!(make(&["+ .example.com"]).match_specific_permit(&mut test_entity("sub.example.com.", "93.184.216.34")));
        assert!(make(&["+ 93.184.216.34"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
        assert!(make(&["+ 93.184.216.0/24"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
        assert!(make(&["+ 2001:db8:1:2::/64"]).match_specific_permit(&mut test_entity("example.com.", "2001:db8:1:2::1")));

        // Broad / wildcard / TLD / scope rules are rejected.
        assert!(!make(&["+ *"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
        assert!(!make(&["+ .com"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
        assert!(!make(&["+ *example*"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
        assert!(!make(&["+ *example.com"]).match_specific_permit(&mut test_entity("subexample.com.", "93.184.216.34")));
        assert!(!make(&["+ 0.0.0.0/0"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
        assert!(!make(&["+ 93.184.0.0/16"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
        assert!(!make(&["+ 2001:db8::/32"]).match_specific_permit(&mut test_entity("example.com.", "2001:db8:1:2::1")));
        assert!(!make(&["+ Global"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));

        // Explicit block before permit also returns false.
        assert!(!make(&["- example.com", "+ example.com"]).match_specific_permit(&mut test_entity("example.com.", "93.184.216.34")));
    }
}
