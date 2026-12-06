// Field names intentionally mirror the JSON wire format of the KAPF API.
#![allow(non_snake_case)]

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const DEFAULT_BASE_URL: &str = "https://api.kitchen-appliances-pf.com/api/kapf/v1/";
pub const X_API_KEY: &str = "x6pdB3r5z2eqDCgwf0gF1Ffre7Au7Km3YoFY0fDh";
pub const USER_AGENT: &str = "KitchenPocketA/5.6.0";

// Auth0 (assets/setting.json + AndroidManifest + strings.xml から判明済みの固定値)
pub const AUTH0_DOMAIN: &str = "auth.digital.panasonic.com";
pub const AUTH0_CLIENT_ID: &str = "w7UI3iLByFFz3GOj6Ef6BCHfPczOcsy8";
#[derive(Clone)]
pub struct KapfClient {
	http: reqwest::blocking::Client,
	pub base_url: String,
	pub token: String,
	pub api_key: String,
}

impl KapfClient {
	pub fn new(base_url: &str, token: &str, api_key: &str) -> Result<Self> {
		let http = reqwest::blocking::Client::builder()
			.user_agent(USER_AGENT)
			.timeout(Duration::from_secs(30))
			.build()?;
		Ok(Self {
			http,
			base_url: base_url.trim_end_matches('/').to_string() + "/",
			token: token.to_string(),
			api_key: api_key.to_string(),
		})
	}

	fn url(&self, path: &str) -> String {
		format!("{}{}", self.base_url, path.trim_start_matches('/'))
	}

	fn auth_headers(&self, rb: reqwest::blocking::RequestBuilder) -> reqwest::blocking::RequestBuilder {
		rb.header("X-API-Key", &self.api_key)
			.header("Content-Type", "application/json")
			.header("Authorization", format!("Bearer {}", self.token))
	}

	fn send(rb: reqwest::blocking::RequestBuilder) -> Result<(u16, String)> {
		let resp = rb.send().context("HTTP request failed")?;
		let status = resp.status().as_u16();
		let body = resp.text().context("failed to read response body")?;
		Ok((status, body))
	}

	pub fn post<B: Serialize>(&self, path: &str, body: &B) -> Result<(u16, String)> {
		Self::send(self.auth_headers(self.http.post(self.url(path))).json(body))
	}

	pub fn put<B: Serialize>(&self, path: &str, body: &B) -> Result<(u16, String)> {
		Self::send(self.auth_headers(self.http.put(self.url(path))).json(body))
	}
}

// ---------------------------------------------------------------------------
// Entities (reverse-engineered from KitchenPocket 5.6.0 smali)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RcOperationStatus {
	#[serde(default)]
	pub status: Option<RcStatus>,
	#[serde(default)]
	pub errorInfo: Option<RcErrorInfo>,
	#[serde(default)]
	pub isChildLock: Option<bool>,
	#[serde(default)]
	pub notEnoughRice: Option<bool>,
	#[serde(default)]
	pub notEnoughWater: Option<bool>,
	#[serde(default)]
	pub reservationChangeableTime: Option<String>,
	#[serde(default)]
	pub time: Option<String>,
	#[serde(default)]
	pub cookingProperties: Option<RcCookingProperties>,
	/// Entity has this field but the app never uses it (smali confirmed).
	/// Device-reported remaining amounts, when present.
	#[serde(default)]
	pub remainingAmount: Option<StatusRemainingAmount>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusRemainingAmount {
	#[serde(default)]
	pub rice: Option<i64>,
	#[serde(default)]
	pub water: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RcStatus {
	#[serde(default)]
	pub id: Option<i64>,
	#[serde(default)]
	pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RcErrorInfo {
	#[serde(default)]
	pub deviceErrorNumber: Option<serde_json::Value>,
	#[serde(default)]
	pub deviceErrorType: Option<String>,
	#[serde(default)]
	pub deviceErrorTitle: Option<String>,
	#[serde(default)]
	pub deviceErrorMessage: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RcCookingProperties {
	#[serde(default)]
	pub riceTypeId: Option<i64>,
	#[serde(default)]
	pub riceBrandId: Option<i64>,
	#[serde(default)]
	pub howToCookId: Option<i64>,
	#[serde(default)]
	pub volume: Option<f64>,
	#[serde(default)]
	pub settingVolume: Option<f64>,
	#[serde(default)]
	pub waterVolume: Option<i64>,
	#[serde(default)]
	pub courseName: Option<String>,
	#[serde(default)]
	pub recipeName: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CookingPropertiesEntity {
	/// 実機は 2.0 (浮動小数) を返すため f64
	#[serde(default)]
	pub maxVolume: Option<f64>,
	#[serde(default)]
	pub riceTypes: Option<Vec<RiceType>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiceType {
	#[serde(default)]
	pub id: Option<i64>,
	#[serde(default)]
	pub name: Option<String>,
	#[serde(default)]
	pub howToCooks: Option<Vec<HowToCook>>,
}

impl HowToCook {
	/// 硬さオフセット (waterVolume) の許容範囲。硬さ非対応の炊き方 (カレー用・おかゆ等) は None
	pub fn water_volume_range(&self) -> Option<(i64, i64)> {
		Some((self.waterVolumeMin?, self.waterVolumeMax?))
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HowToCook {
	#[serde(default)]
	pub id: Option<i64>,
	#[serde(default)]
	pub name: Option<String>,
	#[serde(default)]
	pub reservationEnable: Option<bool>,
	#[serde(default)]
	pub remoteCookingEnable: Option<bool>,
	#[serde(default)]
	pub riceVolumeMin: Option<f64>,
	#[serde(default)]
	pub riceVolumeMax: Option<f64>,
	#[serde(default)]
	pub waterVolumeMin: Option<i64>,
	#[serde(default)]
	pub waterVolumeMax: Option<i64>,
	/// 代表の炊飯時間 [分] (0.75合基準など機種ごとの代表値)
	#[serde(default)]
	pub scheduledTime: Option<i64>,
	/// (riceVolume, waterVolume) ごとの炊飯時間 [分] の一覧
	#[serde(default)]
	pub scheduledTimes: Option<Vec<ScheduledTime>>,
}

/// scheduledTimes の要素: 量と硬さに応じた炊飯時間
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledTime {
	#[serde(default)]
	pub riceVolume: Option<f64>,
	#[serde(default)]
	pub scheduledTime: Option<i64>,
	#[serde(default)]
	pub waterVolume: Option<i64>,
}

/// POST rc/products/remaining-amounts/rice (GET) response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RcRemainingAmountRice {
	#[serde(default)]
	pub message: Option<String>,
	/// 0..100 (% of rice tank)
	#[serde(default)]
	pub remainingAmountRatio: Option<f64>,
	/// Not in the app entity, but accepted if the server returns it (grams 0..2000)
	#[serde(default)]
	pub remainingAmount: Option<i64>,
}

/// PUT rc/products/remaining-amounts/rice request.
/// remainingAmount = grams 0..2000 (= 2kg tank). None (= omitted, Gson drops nulls) clears the display.
#[derive(Debug, Serialize)]
pub struct PutRemainingAmountRiceRequest {
	pub applianceId: String,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub remainingAmount: Option<i64>,
}

/// POST rc/devices/actions/cooking request body (RCCookingRequestEntity).
/// アプリはMoshi serializeNulls()でJSONを生成するため、nullフィールドも
/// "field":null として明示的に送信する (省略すると400 E302L016になる)。
#[derive(Debug, Serialize)]
pub struct CookingRequest {
	pub applianceId: Option<String>,
	pub sessionId: Option<String>,
	pub riceTypeId: Option<i64>,
	pub riceBrandId: Option<i64>,
	pub howToCookId: Option<i64>,
	pub favoriteNo: Option<i64>,
	pub volume: Option<f64>,
	pub waterVolume: Option<i64>,
	pub reservationTime: Option<String>,
	pub registration: Option<bool>,
	pub riceBowl: Option<RiceBowl>,
}

/// 炊飯リクエストのriceBowl (アプリは常に送信。お気に入りから転記)。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiceBowl {
	pub large: Option<i64>,
	pub medium: Option<i64>,
	pub small: Option<i64>,
}

impl Default for RiceBowl {
	fn default() -> Self {
		Self { large: None, medium: None, small: None }
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RCFavoriteProductEntity {
	#[serde(default)]
	pub currentFavoriteNo: Option<i64>,
	#[serde(default)]
	pub favorites: Option<Vec<RCFavorite>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RCFavorite {
	#[serde(default)]
	pub favoriteNo: Option<i64>,
	#[serde(default)]
	pub riceBowl: Option<RiceBowl>,
	#[serde(default)]
	pub volume: Option<f64>,
	#[serde(default)]
	pub waterVolume: Option<i64>,
}

/// POST rc/products/favorite — 炊飯メモリの現在状態を取得。
pub fn get_favorite(client: &KapfClient, appliance_id: &str) -> Result<Option<RCFavorite>> {
	let (status, body) = client.post(
		"rc/products/favorite",
		&ApplianceIdRequest { applianceId: appliance_id.to_string() },
	)?;
	let ent: RCFavoriteProductEntity = parse_json(status, &body)?;
	let favs = ent.favorites.unwrap_or_default();
	let picked = ent
		.currentFavoriteNo
		.and_then(|cur| favs.iter().find(|f| f.favoriteNo == Some(cur)))
		.or_else(|| favs.first());
	Ok(picked.cloned())
}

#[derive(Debug, Serialize)]
pub struct ApplianceIdRequest {
	pub applianceId: String,
}

#[derive(Debug, Serialize)]
pub struct ApplianceSessionIdRequest {
	pub applianceId: String,
	pub sessionId: String,
}

/// Session id as generated by the app: 12 random digits (J6/a.f()).
pub fn new_session_id() -> String {
	use rand::Rng;
	let mut rng = rand::thread_rng();
	let first = rng.gen_range(1..10);
	let rest: String = (0..11).map(|_| char::from(b'0' + rng.gen_range(0..10))).collect();
	format!("{first}{rest}")
}

// ---------------------------------------------------------------------------
// Auth0 token endpoint (https://<domain>/oauth/token)
// - refresh_token grant: アプリも offline_access でログインするため標準的な更新フロー
// - password grant (ROPG): アプリは未使用 (WebView+PKCE)。Auth0テナント側で無効な場合は403
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Auth0Tokens {
	pub access_token: String,
	pub refresh_token: Option<String>,
	pub expires_in_secs: Option<i64>,
}

/// domain は "auth.digital.panasonic.com" 等。テスト用にスキーム付きURLも許容する。
pub fn auth0_base_url(domain: &str) -> String {
	if domain.starts_with("http://") || domain.starts_with("https://") {
		domain.trim_end_matches('/').to_string()
	} else {
		format!("https://{domain}")
	}
}

pub fn auth0_request_token(domain: &str, body: serde_json::Value) -> Result<Auth0Tokens> {
	let url = format!("{}/oauth/token", auth0_base_url(domain));
	let http = reqwest::blocking::Client::builder()
		.timeout(Duration::from_secs(30))
		.build()?;
	let resp = http
		.post(&url)
		.header("Content-Type", "application/json")
		.json(&body)
		.send()
		.with_context(|| format!("POST {url} failed"))?;
	let status = resp.status().as_u16();
	let text = resp.text().context("failed to read response body")?;
	parse_auth0_tokens(status, &text)
}

/// (status, body) → Auth0Tokens (HTTP / JSON両方のエラーを分かりやすく)
pub fn parse_auth0_tokens(status: u16, body: &str) -> Result<Auth0Tokens> {
	if !(200..300).contains(&status) {
		// Auth0 error: {"error":"...","error_description":"..."}
		let (err, desc) = serde_json::from_str::<serde_json::Value>(body)
			.ok()
			.map(|v| {
				(
					v.get("error").and_then(|e| e.as_str()).unwrap_or("").to_string(),
					v.get("error_description")
						.and_then(|e| e.as_str())
						.unwrap_or("")
						.to_string(),
				)
			})
			.unwrap_or_default();
		let mut msg = format!("Auth0 HTTP {status}");
		if !err.is_empty() {
			msg.push_str(&format!(": {err}"));
		}
		if !desc.is_empty() {
			msg.push_str(&format!(" ({desc})"));
		}
		let desc_lower = desc.to_lowercase();
		if err == "unauthorized" || desc_lower.contains("grant_type") || desc_lower.contains("grant type") {
			msg.push_str(
				" ← このグラントはAuth0テナントで無効の可能性があります (config token で手動保存するか、アプリ/ブラウザフローで取得してください)",
			);
		}
		bail!("{}: {}", msg, body_str_trim(body));
	}
	let v: serde_json::Value =
		serde_json::from_str(body).with_context(|| format!("Auth0レスポンスのJSONが不正です: {body}"))?;
	let access_token = v
		.get("access_token")
		.and_then(|t| t.as_str())
		.context("Auth0レスポンスに access_token がありません")?
		.to_string();
	let refresh_token = v
		.get("refresh_token")
		.and_then(|t| t.as_str())
		.map(|s| s.to_string());
	let expires_in_secs = v.get("expires_in").and_then(|e| e.as_i64());
	Ok(Auth0Tokens {
		access_token,
		refresh_token,
		expires_in_secs,
	})
}

fn body_str_trim(body: &str) -> String {
	let b = body.trim();
	if b.len() > 200 {
		format!("{}...", &b[..200])
	} else {
		b.to_string()
	}
}

pub fn parse_json<T: for<'de> Deserialize<'de>>(status: u16, body: &str) -> Result<T> {
	if !(200..300).contains(&status) {
		bail!("HTTP {status}: {body}");
	}
	serde_json::from_str(body).with_context(|| format!("failed to parse response (HTTP {status}): {body}"))
}

#[cfg(test)]
mod tests {

	use super::*;

	#[test]
	fn test_parse_auth0_ok() {
		let t = parse_auth0_tokens(
			200,
			r#"{"access_token":"eyJabc","refresh_token":"v1.rt","expires_in":86400,"token_type":"Bearer"}"#,
		)
		.unwrap();
		assert_eq!(t.access_token, "eyJabc");
		assert_eq!(t.refresh_token.as_deref(), Some("v1.rt"));
		assert_eq!(t.expires_in_secs, Some(86400));
	}

	#[test]
	fn test_parse_auth0_no_refresh() {
		let t = parse_auth0_tokens(200, r#"{"access_token":"eyJabc","expires_in":3600}"#).unwrap();
		assert!(t.refresh_token.is_none());
	}

	#[test]
	fn test_parse_auth0_grant_disabled() {
		let e = parse_auth0_tokens(
			403,
			r#"{"error":"unauthorized","error_description":"grant_type 'password' not allowed"}"#,
		)
		.unwrap_err();
		let msg = format!("{e:#}");
		assert!(msg.contains("grant_type"));
		assert!(msg.to_lowercase().contains("無効") || msg.contains("config token"));
	}

	#[test]
	fn test_parse_auth0_invalid_grant() {
		let e = parse_auth0_tokens(
			400,
			r#"{"error":"invalid_grant","error_description":"Refresh token expired"}"#,
		)
		.unwrap_err();
		assert!(format!("{e:#}").contains("invalid_grant"));
	}

	#[test]
	fn test_auth0_base_url() {
		assert_eq!(auth0_base_url("auth.example.com"), "https://auth.example.com");
		assert_eq!(auth0_base_url("http://127.0.0.1:8899"), "http://127.0.0.1:8899");
	}

	#[test]
	fn test_cooking_request_serialization() {
		// 実機で成功した形状: riceBowl/favoriteNo は含まない (AX1本体が拒否するため)
		let req = CookingRequest {
			applianceId: Some("TEST".to_string()),
			sessionId: Some("123456789012".to_string()),
			riceTypeId: Some(2),
			riceBrandId: None,
			howToCookId: Some(1),
			favoriteNo: Some(1),
			volume: Some(0.5),
			waterVolume: Some(0),
			reservationTime: Some("06:30".to_string()),
			registration: Some(false),
			riceBowl: Some(RiceBowl { large: Some(0), medium: Some(1), small: Some(0) }),
		};
		let json = serde_json::to_string(&req).unwrap();
		assert!(json.contains("\"riceBowl\":{\"large\":0,\"medium\":1,\"small\":0}"), "riceBowlが正しい: {json}");
		assert!(json.contains("\"riceBrandId\":null"), "nullもMoshi serializeNullsで送信: {json}");

		assert!(json.contains("\"waterVolume\":0"), "waterVolumeは必須: {json}");
		assert!(json.contains("\"riceBrandId\":null"), "nullもMoshi serializeNullsで送信: {json}");
	}


	#[test]
	fn test_parse_real_device_cooking_properties() {
		// 2026-11 実機 (SR-AX1) の cooking-properties レスポンス全文。
		// maxVolume が浮動小数 (2.0) で返る点に注意 (i64だと解析エラーになる)。
		let body = r#"{"maxVolume":2.0,"riceBrands":[],"riceTypes":[{"howToCooks":[{"id":1,"name":"銀シャリ～ふつう","proposalQuickCooking":true,"reservationEnable":true,"riceVolumeMax":2.0,"riceVolumeMin":0.5,"scheduledTime":65,"scheduledTimes":[{"riceVolume":0.5,"scheduledTime":56,"waterVolume":-3},{"riceVolume":0.75,"scheduledTime":58,"waterVolume":-3},{"riceVolume":1.0,"scheduledTime":61,"waterVolume":-3},{"riceVolume":1.25,"scheduledTime":62,"waterVolume":-3},{"riceVolume":1.5,"scheduledTime":65,"waterVolume":-3},{"riceVolume":1.75,"scheduledTime":65,"waterVolume":-3},{"riceVolume":2.0,"scheduledTime":65,"waterVolume":-3},{"riceVolume":0.5,"scheduledTime":56,"waterVolume":-2},{"riceVolume":0.75,"scheduledTime":58,"waterVolume":-2},{"riceVolume":1.0,"scheduledTime":60,"waterVolume":-2},{"riceVolume":1.25,"scheduledTime":62,"waterVolume":-2},{"riceVolume":1.5,"scheduledTime":65,"waterVolume":-2},{"riceVolume":1.75,"scheduledTime":65,"waterVolume":-2},{"riceVolume":2.0,"scheduledTime":65,"waterVolume":-2},{"riceVolume":0.5,"scheduledTime":56,"waterVolume":-1},{"riceVolume":0.75,"scheduledTime":58,"waterVolume":-1},{"riceVolume":1.0,"scheduledTime":60,"waterVolume":-1},{"riceVolume":1.25,"scheduledTime":62,"waterVolume":-1},{"riceVolume":1.5,"scheduledTime":65,"waterVolume":-1},{"riceVolume":1.75,"scheduledTime":65,"waterVolume":-1},{"riceVolume":2.0,"scheduledTime":65,"waterVolume":-1},{"riceVolume":0.5,"scheduledTime":52,"waterVolume":0},{"riceVolume":0.75,"scheduledTime":56,"waterVolume":0},{"riceVolume":1.0,"scheduledTime":58,"waterVolume":0},{"riceVolume":1.25,"scheduledTime":60,"waterVolume":0},{"riceVolume":1.5,"scheduledTime":60,"waterVolume":0},{"riceVolume":1.75,"scheduledTime":60,"waterVolume":0},{"riceVolume":2.0,"scheduledTime":60,"waterVolume":0},{"riceVolume":0.5,"scheduledTime":51,"waterVolume":1},{"riceVolume":0.75,"scheduledTime":53,"waterVolume":1},{"riceVolume":1.0,"scheduledTime":55,"waterVolume":1},{"riceVolume":1.25,"scheduledTime":57,"waterVolume":1},{"riceVolume":1.5,"scheduledTime":60,"waterVolume":1},{"riceVolume":1.75,"scheduledTime":60,"waterVolume":1},{"riceVolume":2.0,"scheduledTime":60,"waterVolume":1},{"riceVolume":0.5,"scheduledTime":51,"waterVolume":2},{"riceVolume":0.75,"scheduledTime":53,"waterVolume":2},{"riceVolume":1.0,"scheduledTime":55,"waterVolume":2},{"riceVolume":1.25,"scheduledTime":56,"waterVolume":2},{"riceVolume":1.5,"scheduledTime":60,"waterVolume":2},{"riceVolume":1.75,"scheduledTime":60,"waterVolume":2},{"riceVolume":2.0,"scheduledTime":60,"waterVolume":2},{"riceVolume":0.5,"scheduledTime":51,"waterVolume":3},{"riceVolume":0.75,"scheduledTime":53,"waterVolume":3},{"riceVolume":1.0,"scheduledTime":55,"waterVolume":3},{"riceVolume":1.25,"scheduledTime":56,"waterVolume":3},{"riceVolume":1.5,"scheduledTime":60,"waterVolume":3},{"riceVolume":1.75,"scheduledTime":60,"waterVolume":3},{"riceVolume":2.0,"scheduledTime":60,"waterVolume":3}],"waterVolumeMax":3,"waterVolumeMin":-3},{"id":20,"name":"早炊き","proposalQuickCooking":false,"reservationEnable":true,"riceVolumeMax":2.0,"riceVolumeMin":0.5,"scheduledTime":45,"scheduledTimes":[{"riceVolume":0.5,"scheduledTime":40,"waterVolume":null},{"riceVolume":0.75,"scheduledTime":42,"waterVolume":null},{"riceVolume":1.0,"scheduledTime":44,"waterVolume":null},{"riceVolume":1.25,"scheduledTime":45,"waterVolume":null},{"riceVolume":1.5,"scheduledTime":45,"waterVolume":null},{"riceVolume":1.75,"scheduledTime":45,"waterVolume":null},{"riceVolume":2.0,"scheduledTime":45,"waterVolume":null}],"waterVolumeMax":null,"waterVolumeMin":null},{"id":24,"name":"カレー用","proposalQuickCooking":true,"reservationEnable":true,"riceVolumeMax":2.0,"riceVolumeMin":0.5,"scheduledTime":60,"scheduledTimes":[{"riceVolume":0.5,"scheduledTime":51,"waterVolume":null},{"riceVolume":0.75,"scheduledTime":53,"waterVolume":null},{"riceVolume":1.0,"scheduledTime":55,"waterVolume":null},{"riceVolume":1.25,"scheduledTime":57,"waterVolume":null},{"riceVolume":1.5,"scheduledTime":60,"waterVolume":null},{"riceVolume":1.75,"scheduledTime":60,"waterVolume":null},{"riceVolume":2.0,"scheduledTime":60,"waterVolume":null}],"waterVolumeMax":null,"waterVolumeMin":null},{"id":40,"name":"全がゆ","proposalQuickCooking":false,"reservationEnable":true,"riceVolumeMax":0.5,"riceVolumeMin":0.25,"scheduledTime":70,"scheduledTimes":[{"riceVolume":0.25,"scheduledTime":68,"waterVolume":null},{"riceVolume":0.5,"scheduledTime":70,"waterVolume":null}],"waterVolumeMax":null,"waterVolumeMin":null},{"id":41,"name":"5分がゆ","proposalQuickCooking":false,"reservationEnable":true,"riceVolumeMax":0.25,"riceVolumeMin":0.25,"scheduledTime":70,"scheduledTimes":[{"riceVolume":0.25,"scheduledTime":70,"waterVolume":null}],"waterVolumeMax":null,"waterVolumeMin":null}],"id":2,"name":"無洗米"}]}"#;
		let ent: CookingPropertiesEntity = serde_json::from_str(body).expect("実機レスポンスのパースに失敗");
		assert_eq!(ent.maxVolume, Some(2.0));
		let types = ent.riceTypes.unwrap();
		assert_eq!(types.len(), 1);
		assert_eq!(types[0].id, Some(2));
		assert_eq!(types[0].name.as_deref(), Some("無洗米"));
		let cooks = types[0].howToCooks.as_ref().unwrap();
		assert_eq!(cooks.len(), 5);
		let curry = cooks.iter().find(|c| c.id == Some(24)).unwrap();
		assert_eq!(curry.name.as_deref(), Some("カレー用"));
		assert_eq!(curry.waterVolumeMax, None); // カレー用は硬さ指定不可
		let futsu = cooks.iter().find(|c| c.id == Some(1)).unwrap();
		assert_eq!(futsu.water_volume_range(), Some((-3, 3))); // 銀シャリのみ硬さ指定可
		// 0.75合 ふつう (waterVolume=0) の炊飯時間は56分
		let st = futsu.scheduledTimes.as_ref().unwrap()
			.iter().find(|t| t.riceVolume == Some(0.75) && t.waterVolume == Some(0)).unwrap();
		assert_eq!(st.scheduledTime, Some(56));
	}
}
