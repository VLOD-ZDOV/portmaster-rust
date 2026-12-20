//! Tests against real MaxMind databases, if they are provided.
//!
//! The databases are not part of the repository (MaxMind license), so the test
//! is skipped unless `PM_GEOIP_V4` (and optionally `PM_GEOIP_V6`) point to a
//! database file.

use pm_geoip::GeoIp;

#[test]
fn reads_real_databases_when_available() {
    let Ok(v4) = std::env::var("PM_GEOIP_V4") else {
        eprintln!("skipping: PM_GEOIP_V4 is not set");
        return;
    };

    let geoip = GeoIp::new();
    assert!(!geoip.is_initialized(false));

    geoip.replace_database(&v4, false).unwrap();
    assert!(geoip.is_initialized(false));
    assert!(
        !geoip.is_initialized(true),
        "IPv6 database is still missing"
    );

    // 1.1.1.1 is anycast: the location is remapped to the anycast pseudo
    // country, exactly like Go's AddCountryInfo.
    let anycast = geoip.get_location("1.1.1.1".parse().unwrap()).unwrap();
    assert!(anycast.is_anycast, "{anycast:?}");
    assert_eq!(anycast.country.code, "__");
    assert_eq!(anycast.country.name, "Anycast");
    assert_eq!(anycast.coordinates, anycast.country.center);

    // A regular address gets country information and coordinates.
    let location = geoip
        .get_location("93.184.216.34".parse().unwrap())
        .unwrap();
    assert!(!location.country.code.is_empty(), "{location:?}");
    assert!(!location.country.name.is_empty(), "country info was added");
    assert_eq!(location.country.code.len(), 2, "{location:?}");
    assert_eq!(location.country.continent.code.len(), 2, "{location:?}");
    assert!(
        location.coordinates.latitude != 0.0 || location.coordinates.longitude != 0.0,
        "{location:?}"
    );

    // Addresses without a record return an empty location, not an error.
    let unknown = geoip.get_location("192.0.2.1".parse().unwrap()).unwrap();
    assert!(unknown.country.code.is_empty(), "{unknown:?}");

    if let Ok(v6) = std::env::var("PM_GEOIP_V6") {
        geoip.replace_database(&v6, true).unwrap();
        assert!(geoip.is_initialized(true));
        let location = geoip
            .get_location("2001:4860:4860::8888".parse().unwrap())
            .unwrap();
        assert!(!location.country.code.is_empty(), "{location:?}");
        assert!(!location.country.name.is_empty(), "{location:?}");
    }
}

#[test]
fn resources_are_selected_by_name() {
    let geoip = GeoIp::new();
    match geoip.replace_resource("/nonexistent/geoip.mmdb", "other.mmdb") {
        Err(pm_geoip::Error::UnknownResource(name)) => assert_eq!(name, "other.mmdb"),
        other => panic!("unexpected result: {other:?}"),
    }

    // A known resource is opened (and fails because the file is missing).
    assert!(geoip
        .replace_resource("/nonexistent/geoipv4.mmdb", pm_geoip::V4_RESOURCE)
        .is_err());
    assert!(!geoip.is_initialized(false));
    geoip.clear();
    assert!(!geoip.is_initialized(false));
    assert!(!geoip.is_initialized(true));
}

#[test]
fn mmdb_source_maps_non_empty_and_handles_empty_files() {
    let dir = std::env::temp_dir().join(format!("pm-geoip-mmap-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let empty = dir.join("empty.mmdb");
    std::fs::write(&empty, b"").unwrap();
    let src_empty = pm_geoip::MmdbSource::open_file(&empty).unwrap();
    assert!(src_empty.as_ref().is_empty());

    let data = dir.join("sample.mmdb");
    std::fs::write(&data, b"portmaster-mmap-payload").unwrap();
    let src = pm_geoip::MmdbSource::open_file(&data).unwrap();
    assert_eq!(src.as_ref(), b"portmaster-mmap-payload");
    if let Some(mapped) = src.mapped_file() {
        mapped.advise_dontneed();
        assert_eq!(src.as_ref(), b"portmaster-mmap-payload");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trim_mapped_pages_and_clear_invalidate_cache() {
    let geoip = GeoIp::new();
    let Ok(v4_path) = std::env::var("PM_GEOIP_V4") else {
        geoip.trim_mapped_pages();
        return;
    };
    geoip.replace_database(&v4_path, false).unwrap();
    let ip = "1.1.1.1".parse().unwrap();
    let first = geoip.get_location(ip).unwrap();
    geoip.trim_mapped_pages();
    let second = geoip.get_location(ip).unwrap();
    assert_eq!(first.country.code, second.country.code);
    geoip.clear();
    assert!(geoip.get_location(ip).is_err());
}
