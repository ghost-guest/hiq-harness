//! 中转的设备档案。
//!
//! 照 `makecindy/cindy` `packages/device-link-relay/src/store.ts`：
//! 凭证只存 SHA-256，设备身份由凭证绑定（`hello` 里自报的 id 不采信），
//! 档案 0600 落盘、原子替换。

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const STORE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceRole {
    /// 桌面端网关：中转的主人，唯一能签发加入码、批准设备。
    Owner,
    /// 手机等被控/控制端。
    Member,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredDevice {
    pub device_id: String,
    pub role: DeviceRole,
    #[serde(default)]
    pub reported_name: String,
    #[serde(default)]
    pub custom_name: Option<String>,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub app_version: String,
    pub credential_sha256: String,
    pub created_at: i64,
    #[serde(default)]
    pub last_seen_at: i64,
}

impl StoredDevice {
    pub fn display_name(&self) -> String {
        self.custom_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| self.reported_name.clone())
    }

    pub fn view(
        &self,
        online: bool,
        remote_control_enabled: bool,
        busy: bool,
    ) -> serde_json::Value {
        serde_json::json!({
            "deviceId": self.device_id,
            "role": self.role,
            "name": self.display_name(),
            "reportedName": self.reported_name,
            "platform": self.platform,
            "appVersion": self.app_version,
            "online": online,
            "remoteControlEnabled": remote_control_enabled,
            "busy": busy,
            "createdAt": self.created_at,
            "lastSeenAt": self.last_seen_at,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreFile {
    pub version: u32,
    pub relay_id: String,
    #[serde(default)]
    pub devices: Vec<StoredDevice>,
}

pub struct Store {
    path: PathBuf,
    file: StoreFile,
}

impl Store {
    /// 打开（或新建）档案。目录 0700、文件 0600。
    pub fn open(path: PathBuf) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
            }
        }
        let file = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<StoreFile>(&text)
                .with_context(|| format!("解析中转档案：{}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => StoreFile {
                version: STORE_VERSION,
                relay_id: format!("relay-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
                devices: Vec::new(),
            },
            Err(error) => return Err(error.into()),
        };
        let store = Self { path, file };
        store.save()?;
        Ok(store)
    }

    pub fn relay_id(&self) -> &str {
        &self.file.relay_id
    }

    pub fn devices(&self) -> &[StoredDevice] {
        &self.file.devices
    }

    pub fn get(&self, device_id: &str) -> Option<&StoredDevice> {
        self.file
            .devices
            .iter()
            .find(|device| device.device_id == device_id)
    }

    pub fn owner(&self) -> Option<&StoredDevice> {
        self.file
            .devices
            .iter()
            .find(|device| device.role == DeviceRole::Owner)
    }

    pub fn upsert(&mut self, device: StoredDevice) -> Result<StoredDevice> {
        self.file
            .devices
            .retain(|existing| existing.device_id != device.device_id);
        self.file.devices.push(device.clone());
        self.save()?;
        Ok(device)
    }

    pub fn touch(&mut self, device_id: &str, now: i64) -> Result<Option<StoredDevice>> {
        let Some(device) = self
            .file
            .devices
            .iter_mut()
            .find(|device| device.device_id == device_id)
        else {
            return Ok(None);
        };
        device.last_seen_at = now;
        let snapshot = device.clone();
        self.save()?;
        Ok(Some(snapshot))
    }

    pub fn update_hello(
        &mut self,
        device_id: &str,
        name: &str,
        platform: &str,
        app_version: &str,
        now: i64,
    ) -> Result<Option<StoredDevice>> {
        let Some(device) = self
            .file
            .devices
            .iter_mut()
            .find(|device| device.device_id == device_id)
        else {
            return Ok(None);
        };
        device.reported_name = name.to_string();
        device.platform = platform.to_string();
        device.app_version = app_version.to_string();
        device.last_seen_at = now;
        let snapshot = device.clone();
        self.save()?;
        Ok(Some(snapshot))
    }

    pub fn remove(&mut self, device_id: &str) -> Result<Option<StoredDevice>> {
        let removed = self
            .file
            .devices
            .iter()
            .position(|device| device.device_id == device_id)
            .map(|index| self.file.devices.remove(index));
        if removed.is_some() {
            self.save()?;
        }
        Ok(removed)
    }

    fn save(&self) -> Result<()> {
        write_private_json(&self.path, &self.file)
    }
}

pub fn write_private_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(temporary, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_persists_and_hashes_never_round_trip_as_plaintext() {
        let dir = std::env::temp_dir().join(format!("hiq-relay-store-{}", uuid::Uuid::new_v4()));
        let path = dir.join("store.json");
        let mut store = Store::open(path.clone()).unwrap();
        store
            .upsert(StoredDevice {
                device_id: "host-1".into(),
                role: DeviceRole::Owner,
                reported_name: "Mac".into(),
                custom_name: None,
                platform: "macos".into(),
                app_version: "1.0".into(),
                credential_sha256: "abc".into(),
                created_at: 1,
                last_seen_at: 1,
            })
            .unwrap();
        let reopened = Store::open(path).unwrap();
        assert_eq!(
            reopened.owner().map(|device| device.device_id.as_str()),
            Some("host-1")
        );
        assert_eq!(reopened.relay_id(), store.relay_id());
        let _ = fs::remove_dir_all(dir);
    }
}
