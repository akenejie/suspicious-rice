use anyhow::{bail, Context, Result};
use std::io::IsTerminal;
use std::path::PathBuf;

mod api;
mod platform;
mod state;

use api::{
	new_code_verifier, new_session_id, parse_callback, percent_encode, s256_code_challenge,
	AUTH0_AUDIENCE, AUTH0_CLIENT_ID, AUTH0_DOMAIN, AUTH0_REDIRECT_URI, AUTH0_SCOPE,
	KAPF_API_KEY, KAPF_BASE_URL,
};
use state::{expires_at_string, DeviceInfo};

pub(crate) const CALLBACK_PREFIX: &str = "com.panasonic.jp.kitchenpocket.auth0://";

pub(crate) struct DevicePick {
	pub appliance_id: String,
	pub product_code: Option<String>,
	pub nickname: Option<String>,
	pub product_name: Option<String>,
}

fn main() -> Result<()> {
	// 引数: [OUT_PATH] [--device <番号|id|名前>] [--manual]
	let mut out_path = PathBuf::from(state::STATE_FILE_NAME_DEFAULT);
	let mut device_sel: Option<String> = None;
	let mut manual = false;
	let mut it = std::env::args().skip(1);
	while let Some(a) = it.next() {
		match a.as_str() {
			"--device" => {
				device_sel = Some(it.next().context("--device には値が必要です")?);
			}
			"--manual" => manual = true,
			"-h" | "--help" => {
				println!("Usage: suspicious-rice-login [OUT_PATH] [--device <番号|id|名前>] [--manual]");
				println!("  webviewウィンドウで KitchenPocket にログインし、リダイレクトを検知して");
				println!("  トークンを発行、対話でデバイスを選択して ./suspicious-rice.json に書き出します。");
				println!("  OUT_PATH 既定: ./suspicious-rice.json (既存ファイルは残量スナップショットを保持したままマージ)");
				println!("  --manual  webviewを開かず、URLを手動でブラウザに貼ってリダイレクトURLを貼り付ける方式");
				return Ok(());
			}
			_ => out_path = PathBuf::from(a),
		}
	}

	// テスト用上書き (auth0_domain / base_url / api_key が既存jsonにあれば使う) は
	// デバッグビルドのみ。リリースビルドはAPK埋め込みの正式値のみ使用する
	#[cfg(debug_assertions)]
	let existing = state::load(&out_path)?;
	#[cfg(debug_assertions)]
	let cfg = existing.config.clone().unwrap_or_default();
	#[cfg(not(debug_assertions))]
	let _ = &out_path; // (リリースでは上書きを読まないためのダミー。out_pathは後段で使用)
	#[cfg(debug_assertions)]
	let (domain, base_url, api_key) = {
		(
			cfg.auth0_domain.clone().unwrap_or_else(|| AUTH0_DOMAIN.to_string()),
			cfg.base_url.clone().unwrap_or_else(|| KAPF_BASE_URL.to_string()),
			cfg.api_key.clone().unwrap_or_else(|| KAPF_API_KEY.to_string()),
		)
	};
	#[cfg(not(debug_assertions))]
	let (domain, base_url, api_key) = (
		AUTH0_DOMAIN.to_string(),
		KAPF_BASE_URL.to_string(),
		KAPF_API_KEY.to_string(),
	);

	// PKCE (アプリのWebAuthProviderと同じ構成の /authorize URL)
	let verifier = new_code_verifier();
	let challenge = s256_code_challenge(&verifier);
	let state_param = new_session_id();
	let base = if domain.starts_with("http://") || domain.starts_with("https://") {
		domain.trim_end_matches('/').to_string()
	} else {
		format!("https://{domain}")
	};
	let url = format!(
		"{base}/authorize?response_type=code&client_id={cid}&redirect_uri={ruri}&scope={scope}&audience={aud}&code_challenge={cc}&code_challenge_method=S256&state={st}",
		base = base,
		cid = AUTH0_CLIENT_ID,
		ruri = percent_encode(AUTH0_REDIRECT_URI),
		scope = percent_encode(AUTH0_SCOPE),
		aud = percent_encode(AUTH0_AUDIENCE),
		cc = challenge,
		st = state_param,
	);

	if manual {
		// フォールバック: URLを手動でブラウザに貼り、リダイレクトURLを貼り付けてもらう
		println!("下記URLをブラウザで開き、メールアドレスとパスワードでログインしてください:");
		println!();
		println!("{url}");
		println!();
		let scheme = AUTH0_REDIRECT_URI.split("://").next().unwrap_or("app");
		println!("認証後、リダイレクトURL ({scheme}://...?code=...) を貼り付けてください:");
		let mut line = String::new();
		std::io::stdin().read_line(&mut line).context("標準入力を読めません")?;
		return finish_login(&domain, &line, &verifier, &out_path, &base_url, &api_key, device_sel);
	}

	platform::run_login_window(&url, &domain, &verifier, &out_path, &base_url, &api_key, device_sel)
}

/// リダイレクトURLからトークンを取得し、デバイスを選択してjsonに書き出す
pub(crate) fn finish_login(
	domain: &str,
	redirect_url: &str,
	verifier: &str,
	out_path: &std::path::Path,
	base_url: &str,
	api_key: &str,
	device_sel: Option<String>,
) -> Result<()> {
	let code = parse_callback(redirect_url)?;
	println!("SUCCESS: 認証コードを取得しました。トークンを交換しています...");
	let tokens = api::auth0_request_token(
		domain,
		serde_json::json!({
			"grant_type": "authorization_code",
			"client_id": AUTH0_CLIENT_ID,
			"code": code,
			"code_verifier": verifier,
			"redirect_uri": AUTH0_REDIRECT_URI,
		}),
	)?;
	let has_refresh = tokens.refresh_token.is_some();
	println!(
		"SUCCESS: トークンを発行しました (refresh_token: {})",
		if has_refresh { "あり" } else { "なし" }
	);

	// デバイス選択 (対話)
	let info = select_device(&tokens.access_token, base_url, api_key, &device_sel)?;
	println!("SUCCESS: デバイスを選択しました: applianceId={} name={:?} productCode={:?}",
		info.appliance_id,
		info.nickname.clone().or(info.product_name.clone()),
		info.product_code
	);

	// 既存jsonを保持したままマージ (残量スナップショット等を消さない)
	let mut sf = state::load(out_path)?;
	let cfg = sf.config.get_or_insert_with(Default::default);
	cfg.token = Some(tokens.access_token);
	cfg.refresh_token = tokens.refresh_token;
	cfg.token_expires_at = tokens.expires_in_secs.map(expires_at_string);
	sf.device = Some(DeviceInfo {
		appliance_id: info.appliance_id,
		product_code: info.product_code,
		nickname: info.nickname,
		product_name: info.product_name,
		selected_at: Some(state::now_rfc3339()),
	});
	sf.updated_at = Some(state::now_rfc3339());
	state::save(out_path, &sf)?;
	println!("SUCCESS: {} に書き出しました", out_path.display());
	if !has_refresh {
		eprintln!("warn: refresh_token が取得できませんでした (offline_access が付与されていません)。期限切れ後は再ログインが必要です");
	}
	println!("next: suspicious-rice 本体と同じディレクトリに置き、`setremaining --rice 2kg --water 2合` で残量を初期化してください");
	Ok(())
}

fn device_label(p: &api::DeviceProduct, i: usize) -> String {
	let name = p
		.nickname
		.clone()
		.or_else(|| p.productName.clone())
		.unwrap_or_else(|| "(名称未設定)".to_string());
	let ax = p
		.productCode
		.as_deref()
		.map(|c| c.contains("AX"))
		.unwrap_or(false);
	format!(
		"[{}] {}  productCode={:?}{}  applianceId={}",
		i + 1,
		name,
		p.productCode.clone().unwrap_or_default(),
		if ax { " (炊飯器AX)" } else { "" },
		p.applianceId.clone().unwrap_or_default()
	)
}

/// 登録済みデバイスの一覧を取得して選ぶ (AX炊飯器が1台だけなら自動選択)
fn select_device(
	token: &str,
	base_url: &str,
	api_key: &str,
	sel: &Option<String>,
) -> Result<DevicePick> {
	let products = api::get_devices(token, base_url, api_key)?;
	if products.is_empty() {
		bail!("登録済みデバイスがありません (device/registered が空)");
	}
	let picked: api::DeviceProduct = match sel {
		Some(s) => {
			if let Ok(n) = s.parse::<usize>() {
				if n >= 1 && n <= products.len() {
					products[n - 1].clone()
				} else {
					bail!("--device {n} は一覧の番号 (1-{}) の範囲外です", products.len());
				}
			} else {
				products
					.iter()
					.find(|p| {
						p.applianceId.as_deref() == Some(s.as_str())
							|| p.productCode.as_deref().map(|c| c.contains(s.as_str())).unwrap_or(false)
							|| p.nickname.as_deref().map(|n| n.contains(s.as_str())).unwrap_or(false)
							|| p.productName.as_deref().map(|n| n.contains(s.as_str())).unwrap_or(false)
					})
					.cloned()
					.with_context(|| format!("--device '{s}' に一致するデバイスがありません"))?
			}
		}
		None => {
			let ax: Vec<&api::DeviceProduct> = products
				.iter()
				.filter(|p| p.productCode.as_deref().map(|c| c.contains("AX")).unwrap_or(false))
				.collect();
			if ax.len() == 1 {
				ax[0].clone()
			} else if products.len() == 1 {
				products[0].clone()
			} else if std::io::stdin().is_terminal() {
				println!("デバイスを選択してください:");
				for (i, p) in products.iter().enumerate() {
					println!("  {}", device_label(p, i));
				}
				print!("番号: ");
				use std::io::Write;
				std::io::stdout().flush()?;
				let mut line = String::new();
				std::io::stdin().read_line(&mut line)?;
				let n: usize = line
					.trim()
					.parse()
					.with_context(|| format!("入力 '{line}' を番号として解釈できません"))?;
				if !(1..=products.len()).contains(&n) {
					bail!("番号 {n} は一覧 (1-{}) の範囲外です", products.len());
				}
				products[n - 1].clone()
			} else {
				println!("登録済みデバイス:");
				for (i, p) in products.iter().enumerate() {
					println!("  {}", device_label(p, i));
				}
				bail!("候補が複数あります。--device <番号|applianceId> で指定してください");
			}
		}
	};
	Ok(DevicePick {
		appliance_id: picked
			.applianceId
			.clone()
			.context("applianceId がありません")?,
		product_code: picked.productCode.clone(),
		nickname: picked.nickname.clone(),
		product_name: picked.productName.clone(),
	})
}
