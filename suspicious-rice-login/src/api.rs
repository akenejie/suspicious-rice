// Field names intentionally mirror the JSON wire format of the KAPF/Auth0 APIs.
#![allow(non_snake_case)]

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;

// Auth0 (assets/setting.json + AndroidManifest + strings.xml から判明済みの固定値)
pub const AUTH0_DOMAIN: &str = "auth.digital.panasonic.com";
pub const AUTH0_CLIENT_ID: &str = "w7UI3iLByFFz3GOj6Ef6BCHfPczOcsy8";
/// アプリのRedirectActivity (AndroidManifest) と同じカスタムスキームコールバック
pub const AUTH0_REDIRECT_URI: &str =
	"com.panasonic.jp.kitchenpocket.auth0://auth.digital.panasonic.com/android/com.panasonic.jp.kitchenpocket/callback";
pub const AUTH0_SCOPE: &str =
	"openid kitchenpocket.service smartrf_prd.control eatpick.service demand_response.service offline_access";
pub const AUTH0_AUDIENCE: &str = "https://club.panasonic.jp/w7UI3iLByFFz3GOj6Ef6BCHfPczOcsy8/api/v1/";

// KAPF
pub const KAPF_BASE_URL: &str = "https://api.kitchen-appliances-pf.com/api/kapf/v1/";
pub const KAPF_API_KEY: &str = "x6pdB3r5z2eqDCgwf0gF1Ffre7Au7Km3YoFY0fDh";
pub const USER_AGENT: &str = "KitchenPocketA/5.6.0";

/// ログインwebviewのUser-Agent。
/// アプリはAuth0 SDKがCustom Tab (AndroidのChrome) を開くため、ログイン時のUAは
/// 実質「AndroidのモバイルChrome」。両OSでこれに合わせる (モバイルレイアウト描画)。
pub const LOGIN_USER_AGENT: &str =
	"Mozilla/5.0 (Linux; Android 13) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Mobile Safari/537.36";

// ---------------------------------------------------------------------------
// PKCE (Authorization Code + S256) — アプリのWebAuthProviderと同じフロー
// ---------------------------------------------------------------------------

pub fn new_code_verifier() -> String {
	use base64::Engine;
	use rand::RngCore;
	let mut bytes = [0u8; 32];
	rand::thread_rng().fill_bytes(&mut bytes);
	base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// S256 code_challenge = base64url(sha256(code_verifier))
pub fn s256_code_challenge(verifier: &str) -> String {
	use base64::Engine;
	use sha2::{Digest, Sha256};
	let digest = Sha256::digest(verifier.as_bytes());
	base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

pub fn percent_encode(s: &str) -> String {
	let mut out = String::with_capacity(s.len());
	for b in s.bytes() {
		match b {
			b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
			_ => out.push_str(&format!("%{b:02X}")),
		}
	}
	out
}

/// 貼り付けられたリダイレクトURLから code / error を取り出す
pub fn parse_callback(pasted: &str) -> Result<String> {
	let t = pasted.trim().trim_matches('"').trim_matches('\'');
	let q = t.split_once('?').map(|(_, q)| q).unwrap_or("");
	let mut code = None;
	let mut error = None;
	let mut error_desc = None;
	for kv in q.split('&') {
		if let Some((k, v)) = kv.split_once('=') {
			match k {
				"code" => code = Some(v.to_string()),
				"error" => error = Some(v.to_string()),
				"error_description" => error_desc = Some(percent_decode(v)),
				_ => {}
			}
		}
	}
	if let Some(e) = error {
		bail!(
			"認証が失敗しました: {e}{}",
			error_desc.map(|d| format!(" ({d})")).unwrap_or_default()
		);
	}
	code.filter(|c| !c.is_empty())
		.with_context(|| "code が見つかりません (リダイレクトURLに ?code=... がありません)")
}

fn percent_decode(s: &str) -> String {
	let bytes = s.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut i = 0;
	while i < bytes.len() {
		match bytes[i] {
			b'%' if i + 2 < bytes.len() => {
				let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
				if let Ok(v) = u8::from_str_radix(hex, 16) {
					out.push(v);
					i += 3;
				} else {
					out.push(bytes[i]);
					i += 1;
				}
			}
			b'+' => {
				out.push(b' ');
				i += 1;
			}
			b => {
				out.push(b);
				i += 1;
			}
		}
	}
	String::from_utf8_lossy(&out).to_string()
}

// ---------------------------------------------------------------------------
// Auth0 token endpoint
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Auth0Tokens {
	pub access_token: String,
	pub refresh_token: Option<String>,
	pub expires_in_secs: Option<i64>,
}

pub fn parse_auth0_tokens(status: u16, body: &str) -> Result<Auth0Tokens> {
	if !(200..300).contains(&status) {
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
		bail!("{}: {}", msg, body_trim(body));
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

fn body_trim(body: &str) -> String {
	let b = body.trim();
	if b.len() > 200 {
		format!("{}...", &b[..200])
	} else {
		b.to_string()
	}
}

/// domain は "auth.digital.panasonic.com" 等。テスト用にスキーム付きURLも許容する。
pub fn auth0_request_token(domain: &str, body: serde_json::Value) -> Result<Auth0Tokens> {
	let base = if domain.starts_with("http://") || domain.starts_with("https://") {
		domain.trim_end_matches('/').to_string()
	} else {
		format!("https://{domain}")
	};
	let url = format!("{base}/oauth/token");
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

// ---------------------------------------------------------------------------
// KAPF client (device/registered のみ)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceEntity {
	#[serde(default)]
	pub products: Option<Vec<DeviceProduct>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceProduct {
	#[serde(default)]
	pub applianceId: Option<String>,
	#[serde(default)]
	pub productCode: Option<String>,
	#[serde(default)]
	pub productName: Option<String>,
	#[serde(default)]
	pub nickname: Option<String>,
}

pub fn get_devices(token: &str, base_url: &str, api_key: &str) -> Result<Vec<DeviceProduct>> {
	let http = reqwest::blocking::Client::builder()
		.user_agent(USER_AGENT)
		.timeout(Duration::from_secs(30))
		.build()?;
	let url = format!("{}/device/registered", base_url.trim_end_matches('/'));
	let resp = http
		.get(&url)
		.query(&[("isIotDevice", "true")])
		.header("X-API-Key", api_key)
		.header("Content-Type", "application/json")
		.header("Authorization", format!("Bearer {token}"))
		.send()
		.with_context(|| format!("GET {url} failed"))?;
	let status = resp.status().as_u16();
	let body = resp.text().context("failed to read response body")?;
	if !(200..300).contains(&status) {
		bail!("HTTP {status}: {body}");
	}
	let ent: DeviceEntity = serde_json::from_str(&body)
		.with_context(|| format!("failed to parse response (HTTP {status}): {body}"))?;
	Ok(ent.products.unwrap_or_default())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_pkce_roundtrip() {
		let v = new_code_verifier();
		assert_eq!(v.len(), 43);
		assert!(!v.contains('+') && !v.contains('/') && !v.contains('='));
		// RFC 7636 appendix B
		assert_eq!(
			s256_code_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
			"E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
		);
	}

	#[test]
	fn test_parse_callback() {
		assert_eq!(
			parse_callback(
				"com.panasonic.jp.kitchenpocket.auth0://auth.digital.panasonic.com/android/com.panasonic.jp.kitchenpocket/callback?code=AbCdEf123&state=x"
			)
			.unwrap(),
			"AbCdEf123"
		);
		assert_eq!(parse_callback("https://x/cb?code=tok-901").unwrap(), "tok-901");
		assert!(parse_callback("https://x/cb?state=only").is_err());
		let e = parse_callback("app://cb?error=access_denied&error_description=User+cancelled").unwrap_err();
		assert!(format!("{e:#}").contains("access_denied"));
	}

	#[test]
	fn test_percent_encode() {
		assert_eq!(
			percent_encode("a://b/c?d=e f"),
			"a%3A%2F%2Fb%2Fc%3Fd%3De%20f"
		);
	}

}

/// セッション用ランダム文字列 (stateパラメータ等)。本体と同じ12桁乱数
pub fn new_session_id() -> String {
	use rand::Rng;
	let mut rng = rand::thread_rng();
	let first = rng.gen_range(1..10);
	let rest: String = (0..11).map(|_| char::from(b'0' + rng.gen_range(0..10))).collect();
	format!("{first}{rest}")
}
