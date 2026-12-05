use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// デフォルト出力ファイル名 (suspicious-rice 本体と同じ)
pub const STATE_FILE_NAME_DEFAULT: &str = "suspicious-rice.json";

/// suspicious-rice 本体と同じ形式の設定+スナップショットJSON。
/// 既存ファイルがあれば読み込んでマージする (残量スナップショット等を消さない)。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StateFile {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub config: Option<Config>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub device: Option<DeviceInfo>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub rice_g: Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub water_gou: Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub api_key: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub base_url: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub token: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub refresh_token: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub token_expires_at: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub auth0_domain: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub spec: Option<Spec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Spec {
	pub rice_tank_g: f64,
	pub gou_grams: f64,
	pub water_tank_gou: f64,
	pub water_tank_ml: f64,
}

// 本体 (suspicious-rice) と同じデフォルト。実測値: 米154.4g/合、水タンク600ml=2合
impl Default for Spec {
	fn default() -> Self {
		Self {
			rice_tank_g: 2000.0,
			gou_grams: 154.4,
			water_tank_gou: 2.0,
			water_tank_ml: 600.0,
		}
	}
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceInfo {
	pub appliance_id: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub product_code: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub nickname: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub product_name: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub selected_at: Option<String>,
}

pub fn load(path: &Path) -> Result<StateFile> {
	if !path.exists() {
		return Ok(StateFile::default());
	}
	let text = std::fs::read_to_string(path).with_context(|| format!("{} を読み込めません", path.display()))?;
	serde_json::from_str(&text).with_context(|| format!("{} のJSONが不正です", path.display()))
}

pub fn save(path: &Path, state: &StateFile) -> Result<()> {
	use std::io::Write;
	let json = serde_json::to_string(state)?;
	let mut f = std::fs::OpenOptions::new()
		.create(true)
		.truncate(true)
		.write(true)
		.open(path)
		.with_context(|| format!("{} に書き込めません", path.display()))?;
	f.write_all(json.as_bytes())?;
	f.write_all(b"\n")?;
	// トークン等を含むためオーナーのみ読み書き可にする
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
	}
	Ok(())
}

pub fn now_rfc3339() -> String {
	chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// expires_in[秒] → 期限時刻 (実際より5分早い余裕値) のRFC3339文字列
pub fn expires_at_string(expires_in_secs: i64) -> String {
	use chrono::TimeZone;
	let margin = 300i64;
	let at = chrono::Local::now() + chrono::Duration::seconds((expires_in_secs - margin).max(60));
	chrono::Local
		.from_local_datetime(&at.naive_local())
		.single()
		.map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
		.unwrap_or_else(|| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_merge_preserves_snapshot() {
		// 既存スナップショットがあるjsonにログイン結果を上書きしても残量が消えないこと
		let existing = r#"{
			"config": {"base_url": "https://example.invalid/api/kapf/v1/", "spec": {"rice_tank_g": 2000.0, "gou_grams": 154.4, "water_tank_gou": 2.0, "water_tank_ml": 600.0}},
			"device": {"appliance_id": "OLD", "nickname": "炊飯器"},
			"rice_g": 1700.0,
			"water_gou": 1.5,
			"updated_at": "2026-01-01T00:00:00+09:00"
		}"#;
		let mut sf: StateFile = serde_json::from_str(existing).unwrap();
		let cfg = sf.config.get_or_insert_with(Default::default);
		cfg.token = Some("eyJnew".to_string());
		cfg.refresh_token = Some("v1.new".to_string());
		cfg.token_expires_at = Some(expires_at_string(86400));
		sf.device = Some(DeviceInfo {
			appliance_id: "NEW".to_string(),
			product_code: Some("AX".to_string()),
			nickname: None,
			product_name: None,
			selected_at: Some(now_rfc3339()),
		});

		assert_eq!(sf.rice_g, Some(1700.0));
		assert_eq!(sf.water_gou, Some(1.5));

		assert_eq!(sf.config.as_ref().unwrap().base_url.as_deref(), Some("https://example.invalid/api/kapf/v1/"));
		assert_eq!(sf.device.as_ref().unwrap().appliance_id, "NEW");

		// 本体と同じ形式でシリアライズできること
		let text = serde_json::to_string(&sf).unwrap();
		let back: StateFile = serde_json::from_str(&text).unwrap();
		assert_eq!(back.rice_g, Some(1700.0));
	}

	#[test]
	fn test_expires_at_margin() {
		let now = chrono::Local::now();
		let s = expires_at_string(86400);
		let dt = chrono::DateTime::parse_from_rfc3339(&s).unwrap();
		let diff = (dt.with_timezone(&chrono::Local) - now).num_seconds();
		assert!(diff > 85000 - 60 && diff <= 86400 - 300 + 5, "diff={diff}");
	}
}
