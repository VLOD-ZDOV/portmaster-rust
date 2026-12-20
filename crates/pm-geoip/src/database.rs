//! MaxMind database access, a port of Go `service/intel/geoip/{database,lookup}.go`.
//!
//! The Go implementation keeps a worker that reloads databases from
//! `service/updates`. This crate only provides the database handle: callers
//! load (or replace) databases with [`GeoIp::replace_database`].

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, RwLock};

use maxminddb::Reader;
use serde::Deserialize;

use crate::{Coordinates, CountryInfo, Location};

/// Filename of the IPv4 database resource.
pub const V4_RESOURCE: &str = "geoipv4.mmdb";
/// Filename of the IPv6 database resource.
pub const V6_RESOURCE: &str = "geoipv6.mmdb";

/// A reader over one of the MaxMind databases backed by a read-only memory
/// mapping (matching the Go implementation's mmap behavior).
pub type MmdbReader = Reader<crate::MmdbSource>;

/// Errors of the GeoIP database.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("geoip database not available")]
    DatabaseNotAvailable,
    #[error("maxminddb: {0}")]
    Maxmind(#[from] maxminddb::MaxMindDbError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("unknown geoip resource: {0}")]
    UnknownResource(String),
}

/// Result type of the GeoIP database.
pub type Result<T> = std::result::Result<T, Error>;

/// The raw record of a MaxMind database, as used by the Go package struct tags.
#[derive(Debug, Default, Deserialize)]
struct MmdbRecord {
    #[serde(default)]
    country: MmdbCountry,
    #[serde(default)]
    location: MmdbLocation,
    #[serde(default)]
    autonomous_system_number: u32,
    #[serde(default)]
    autonomous_system_organization: String,
    #[serde(default)]
    is_anycast: bool,
    #[serde(default)]
    is_satellite_provider: bool,
    #[serde(default)]
    is_anonymous_proxy: bool,
}

#[derive(Debug, Default, Deserialize)]
struct MmdbCountry {
    #[serde(default, rename = "iso_code")]
    iso_code: String,
}

#[derive(Debug, Default, Deserialize)]
struct MmdbLocation {
    #[serde(default)]
    accuracy_radius: u16,
    #[serde(default, deserialize_with = "deserialize_float")]
    latitude: f64,
    #[serde(default, deserialize_with = "deserialize_float")]
    longitude: f64,
}

/// Deserializes a coordinate stored as either a 32-bit or a 64-bit float.
///
/// MaxMind databases store coordinates as `float` (32-bit), while Go's decoder
/// converts them into the `float64` struct fields transparently.
fn deserialize_float<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<f64, D::Error> {
    struct FloatVisitor;

    impl<'de> serde::de::Visitor<'de> for FloatVisitor {
        type Value = f64;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a floating point number")
        }

        fn visit_f32<E: serde::de::Error>(self, value: f32) -> std::result::Result<f64, E> {
            Ok(f64::from(value))
        }

        fn visit_f64<E: serde::de::Error>(self, value: f64) -> std::result::Result<f64, E> {
            Ok(value)
        }

        fn visit_i64<E: serde::de::Error>(self, value: i64) -> std::result::Result<f64, E> {
            Ok(value as f64)
        }

        fn visit_u64<E: serde::de::Error>(self, value: u64) -> std::result::Result<f64, E> {
            Ok(value as f64)
        }
    }

    deserializer.deserialize_any(FloatVisitor)
}

const GEOIP_CACHE_MAX: usize = 2048;

struct DbSlot {
    reader: Arc<MmdbReader>,
    mapped: Option<Arc<crate::MappedFile>>,
}

/// Holds the IPv4 and IPv6 GeoIP databases.
#[derive(Default)]
pub struct GeoIp {
    v4: RwLock<Option<DbSlot>>,
    v6: RwLock<Option<DbSlot>>,
    cache: RwLock<HashMap<IpAddr, Location>>,
}

impl GeoIp {
    /// Creates an empty GeoIP handle.
    pub fn new() -> GeoIp {
        GeoIp::default()
    }

    /// Replaces (or initially sets) the database for the given IP version,
    /// like Go `ReplaceDatabase`.
    ///
    /// The previous reader is dropped once the last lookup using it finished.
    pub fn replace_database(&self, path: impl AsRef<std::path::Path>, v6: bool) -> Result<()> {
        let source = crate::MmdbSource::open_file(path.as_ref())?;
        let mapped = source.mapped_file();
        let reader = Reader::from_source(source)?;
        // Drop pages faulted while building maxminddb's prefix table.
        if let Some(ref m) = mapped {
            m.advise_dontneed();
        }
        let slot = if v6 { &self.v6 } else { &self.v4 };
        *slot.write().unwrap_or_else(|error| error.into_inner()) = Some(DbSlot {
            reader: Arc::new(reader),
            mapped,
        });
        self.cache.write().unwrap_or_else(|error| error.into_inner()).clear();
        Ok(())
    }

    /// Drops both IPv4 and IPv6 readers, releasing mapped file handles (used
    /// on Windows before replacing `.mmdb` files during intel updates).
    pub fn clear(&self) {
        *self.v4.write().unwrap_or_else(|error| error.into_inner()) = None;
        *self.v6.write().unwrap_or_else(|error| error.into_inner()) = None;
        self.cache.write().unwrap_or_else(|error| error.into_inner()).clear();
    }

    /// Releases clean resident MMDB pages back to the OS without unmapping.
    pub fn trim_mapped_pages(&self) {
        for slot in [&self.v4, &self.v6] {
            if let Some(entry) = slot.read().unwrap_or_else(|error| error.into_inner()).as_ref() {
                if let Some(ref mapped) = entry.mapped {
                    mapped.advise_dontneed();
                }
            }
        }
    }

    /// Replaces a database by its update resource name, like the Go updater
    /// (`geoipv4.mmdb` / `geoipv6.mmdb`).
    pub fn replace_resource(
        &self,
        path: impl AsRef<std::path::Path>,
        resource: &str,
    ) -> Result<()> {
        match resource {
            V4_RESOURCE => self.replace_database(path, false),
            V6_RESOURCE => self.replace_database(path, true),
            other => Err(Error::UnknownResource(other.to_string())),
        }
    }

    /// Replaces the database from an already opened reader.
    pub fn replace_reader(&self, reader: Arc<MmdbReader>, v6: bool) {
        let slot = if v6 { &self.v6 } else { &self.v4 };
        *slot.write().unwrap_or_else(|error| error.into_inner()) = Some(DbSlot {
            reader,
            mapped: None,
        });
        self.cache.write().unwrap_or_else(|error| error.into_inner()).clear();
    }

    /// Returns whether a database is available for the given IP version,
    /// like Go `IsInitialized`.
    pub fn is_initialized(&self, v6: bool) -> bool {
        self.reader(v6).is_some()
    }

    /// Returns the reader for the given IP version, if a database is loaded.
    pub fn reader(&self, v6: bool) -> Option<Arc<MmdbReader>> {
        let slot = if v6 { &self.v6 } else { &self.v4 };
        slot.read()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .map(|entry| Arc::clone(&entry.reader))
    }

    /// Returns the location of an IP address, like Go `GetLocation`.
    ///
    /// The result is enriched with the country information.
    pub fn get_location(&self, ip: IpAddr) -> Result<Location> {
        // Go decides by `ip.To4() == nil`, so IPv4-mapped IPv6 addresses
        // such as ::ffff:192.0.2.1 must use the IPv4 database.
        let ip = ip.to_canonical();
        let v6 = ip.is_ipv6();
        let reader = self.reader(v6).ok_or(Error::DatabaseNotAvailable)?;
        if let Some(cached) = self
            .cache
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .get(&ip)
        {
            return Ok(cached.clone());
        }
        // A missing record leaves the location empty, like Go.
        let record: MmdbRecord = reader.lookup(ip)?.decode()?.unwrap_or_default();

        let mut location = Location {
            country: CountryInfo {
                code: record.country.iso_code,
                ..CountryInfo::default()
            },
            coordinates: Coordinates {
                accuracy_radius: record.location.accuracy_radius,
                latitude: record.location.latitude,
                longitude: record.location.longitude,
            },
            asn: record.autonomous_system_number,
            as_org: record.autonomous_system_organization,
            is_anycast: record.is_anycast,
            is_satellite_provider: record.is_satellite_provider,
            is_anonymous_proxy: record.is_anonymous_proxy,
        };
        location.add_country_info();
        {
            let mut cache = self.cache.write().unwrap_or_else(|error| error.into_inner());
            if cache.len() >= GEOIP_CACHE_MAX {
                cache.clear();
            }
            cache.insert(ip, location.clone());
        }
        Ok(location)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_database_is_reported() {
        let geoip = GeoIp::new();
        assert!(!geoip.is_initialized(false));
        assert!(!geoip.is_initialized(true));
        match geoip.get_location("192.0.2.1".parse().unwrap()) {
            Err(Error::DatabaseNotAvailable) => {}
            other => panic!("unexpected result: {other:?}"),
        }
    }
}
