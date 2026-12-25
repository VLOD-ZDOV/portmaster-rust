//! Persistent storage of user-defined Zapret profiles in `pm-database`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use pm_database::{DatabaseInfo, Databases, Interface, Key, Meta, Options, Record};
use serde::{Deserialize, Serialize};

use crate::model::{StrategyCheckResult, ZapretProfile};
use crate::{Error, Result};

/// Database name where custom Zapret profiles and check results are stored.
pub const ZAPRET_DB: &str = "zapret";
const PROFILES_KEY: &str = "profiles";
const CHECKS_KEY: &str = "checks";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredProfiles {
    #[serde(default)]
    profiles: Vec<ZapretProfile>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredChecks {
    #[serde(default)]
    checks: HashMap<String, StrategyCheckResult>,
}

/// Persistent store backed by `pm-database`.
pub struct ZapretStore {
    db: Interface,
    op_lock: Mutex<()>,
}

impl ZapretStore {
    pub fn new(databases: &Arc<Databases>) -> Result<Self> {
        if !databases.is_registered(ZAPRET_DB) {
            databases.register(DatabaseInfo {
                name: ZAPRET_DB.to_string(),
                description: "Custom Zapret DPI bypass strategy profiles".to_string(),
                storage_type: "sqlite".to_string(),
                shadow_delete: false,
            })?;
        }
        Ok(Self {
            db: databases.interface(Options {
                local: true,
                internal: true,
                ..Options::default()
            }),
            op_lock: Mutex::new(()),
        })
    }

    pub fn list_custom_profiles(&self) -> Result<Vec<ZapretProfile>> {
        let full_key = format!("{ZAPRET_DB}:{PROFILES_KEY}");
        let record = match self.db.get(&full_key) {
            Ok(record) => record,
            Err(pm_database::Error::NotFound) => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let parsed = record.decode::<StoredProfiles>()?;
        Ok(parsed.profiles)
    }

    fn save_all(&self, profiles: &[ZapretProfile]) -> Result<()> {
        let key = Key::new(ZAPRET_DB, PROFILES_KEY);
        let payload = StoredProfiles {
            profiles: profiles.to_vec(),
        };
        let record = Record::from_typed(key, Meta::default(), &payload)?;
        self.db.put(record)?;
        Ok(())
    }

    pub fn upsert_profile(&self, mut profile: ZapretProfile) -> Result<ZapretProfile> {
        let _guard = self.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        profile.builtin = false;
        let mut list = self.list_custom_profiles()?;
        if let Some(existing) = list.iter_mut().find(|p| p.id == profile.id) {
            *existing = profile.clone();
        } else {
            list.push(profile.clone());
        }
        self.save_all(&list)?;
        Ok(profile)
    }

    pub fn delete_profile(&self, id: &str) -> Result<()> {
        let _guard = self.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = self.list_custom_profiles()?;
        let before = list.len();
        list.retain(|p| p.id != id);
        if list.len() == before {
            return Err(Error::ProfileNotFound(id.to_string()));
        }
        self.save_all(&list)?;
        Ok(())
    }

    pub fn list_checks(&self) -> Result<HashMap<String, StrategyCheckResult>> {
        let full_key = format!("{ZAPRET_DB}:{CHECKS_KEY}");
        let record = match self.db.get(&full_key) {
            Ok(record) => record,
            Err(pm_database::Error::NotFound) => return Ok(HashMap::new()),
            Err(err) => return Err(err.into()),
        };
        let parsed = record.decode::<StoredChecks>()?;
        Ok(parsed.checks)
    }

    fn save_checks(&self, checks: &HashMap<String, StrategyCheckResult>) -> Result<()> {
        let key = Key::new(ZAPRET_DB, CHECKS_KEY);
        let payload = StoredChecks {
            checks: checks.clone(),
        };
        let record = Record::from_typed(key, Meta::default(), &payload)?;
        self.db.put(record)?;
        Ok(())
    }

    pub fn upsert_check(&self, check: StrategyCheckResult) -> Result<()> {
        let _guard = self.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.list_checks().unwrap_or_default();
        map.insert(check.profile_id.clone(), check);
        self.save_checks(&map)
    }

    pub fn upsert_checks(&self, checks: &[StrategyCheckResult]) -> Result<()> {
        if checks.is_empty() {
            return Ok(());
        }
        let _guard = self.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.list_checks().unwrap_or_default();
        for c in checks {
            map.insert(c.profile_id.clone(), c.clone());
        }
        self.save_checks(&map)
    }

    pub fn clear_checks(&self) -> Result<()> {
        let _guard = self.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.save_checks(&HashMap::new())
    }
}
