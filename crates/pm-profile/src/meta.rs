//! Metadata tracking profile states (e.g. deleted vs seen), port of Go `service/profile/meta.go`.

use std::collections::HashMap;
use pm_database::{Interface, Key, Meta, Record};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const PROFILES_METADATA_KEY: &str = "core:profile-states";
pub const META_STATE_SEEN: &str = "seen";
pub const META_STATE_DELETED: &str = "deleted";

/// Deleted markers are kept for 30 days, like Go `removeDeletedEntriesAfter`.
const REMOVE_DELETED_ENTRIES_AFTER: i64 = 30 * 24 * 60 * 60;

fn serialize_at<S>(at: &i64, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(&pm_dsd::gotime::format_rfc3339(*at))
}

fn deserialize_at<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    struct AtVisitor;
    impl<'de> serde::de::Visitor<'de> for AtVisitor {
        type Value = i64;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("an RFC3339 timestamp string or unix timestamp integer")
        }
        fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
            Ok(v)
        }
        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
            i64::try_from(v).map_err(|_| E::custom("timestamp out of range"))
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            if v.is_empty() {
                return Ok(0);
            }
            pm_dsd::gotime::parse_rfc3339(v)
                .ok_or_else(|| E::custom(format!("invalid RFC3339 timestamp: {v}")))
        }
        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(0)
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(0)
        }
    }
    deserializer.deserialize_any(AtVisitor)
}

/// Describes the life-cycle state of a profile.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetaState {
    #[serde(rename = "State")]
    pub state: String,
    #[serde(
        rename = "At",
        default,
        serialize_with = "serialize_at",
        deserialize_with = "deserialize_at"
    )]
    pub at: i64,
}

/// Metadata table keeping track of deleted profiles so they do not resurrect.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProfilesMetadata {
    #[serde(rename = "States", default)]
    pub states: HashMap<String, MetaState>,
}

impl ProfilesMetadata {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads the profile metadata record from database.
    pub fn load(db: &Interface) -> Self {
        match db.get(PROFILES_METADATA_KEY) {
            Ok(record) => match serde_json::from_slice(&record.data) {
                Ok(meta) => meta,
                Err(error) => {
                    // A malformed record must not pass silently: losing the
                    // deleted markers resurrects removed profiles.
                    tracing::error!(
                        %error,
                        "profile metadata record is malformed, starting with empty state; \
                         previously deleted profiles may reappear"
                    );
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    /// Removes expired deleted markers, like Go `ProfilesMetadata.Clean`.
    pub fn clean(&mut self) {
        let now = crate::now();
        self.states.retain(|_, state| {
            state.state != META_STATE_DELETED || now - state.at <= REMOVE_DELETED_ENTRIES_AFTER
        });
    }

    /// Saves the metadata record back to the database.
    pub fn save(&self, db: &Interface) -> Result<(), pm_database::Error> {
        let mut cleaned = self.clone();
        cleaned.clean();
        let data = serde_json::to_vec(&cleaned)
            .map_err(|_| pm_database::Error::RecordMalformed)?;
        // Preserve the original creation timestamp across saves.
        let created = db
            .get_meta(PROFILES_METADATA_KEY)
            .map(|meta| meta.created)
            .unwrap_or(0);
        db.put(Record {
            key: Key::parse(PROFILES_METADATA_KEY),
            meta: Meta {
                created,
                modified: crate::now(),
                ..Meta::default()
            },
            format: pm_dsd::format::JSON,
            data,
        })
    }

    /// Marks a profile ID as deleted.
    pub fn mark_deleted(&mut self, id: &str) {
        self.states.insert(
            id.to_string(),
            MetaState {
                state: META_STATE_DELETED.to_string(),
                at: crate::now(),
            },
        );
    }

    /// Marks a profile ID as seen, overwriting any previous state (including deleted).
    pub fn mark_seen(&mut self, id: &str) {
        self.states.insert(
            id.to_string(),
            MetaState {
                state: META_STATE_SEEN.to_string(),
                at: crate::now(),
            },
        );
    }

    /// Returns whether the profile ID has been marked deleted.
    pub fn is_deleted(&self, id: &str) -> bool {
        self.states
            .get(id)
            .is_some_and(|s| s.state == META_STATE_DELETED)
    }
}
