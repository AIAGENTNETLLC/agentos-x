//! In-memory simulated device plane (CI + offline demo).

use crate::error::{EdgeError, Result};
use crate::profiles::DeviceProfile;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct SimStore {
    inner: Arc<Mutex<HashMap<String, Value>>>,
}

impl SimStore {
    pub fn from_profile(profile: &DeviceProfile) -> Self {
        let mut map = HashMap::new();
        for t in &profile.tags {
            let v = t
                .default
                .clone()
                .unwrap_or_else(|| Value::Null);
            map.insert(t.id.clone(), v);
        }
        Self {
            inner: Arc::new(Mutex::new(map)),
        }
    }

    pub fn list_values(&self) -> Result<HashMap<String, Value>> {
        Ok(self
            .inner
            .lock()
            .map_err(|e| EdgeError::Io(e.to_string()))?
            .clone())
    }

    pub fn get(&self, tag_id: &str) -> Result<Value> {
        let g = self
            .inner
            .lock()
            .map_err(|e| EdgeError::Io(e.to_string()))?;
        g.get(tag_id)
            .cloned()
            .ok_or_else(|| EdgeError::NotFound(format!("tag {tag_id}")))
    }

    pub fn set(&self, tag_id: &str, value: Value) -> Result<()> {
        let mut g = self
            .inner
            .lock()
            .map_err(|e| EdgeError::Io(e.to_string()))?;
        if !g.contains_key(tag_id) {
            return Err(EdgeError::NotFound(format!("tag {tag_id}")));
        }
        g.insert(tag_id.to_string(), value);
        Ok(())
    }
}
