use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

mod api;
mod state;

use api::{
	auth0_request_token, get_favorite, new_session_id, parse_json, ApplianceIdRequest, ApplianceSessionIdRequest,
	CookingPropertiesEntity, CookingRequest, HowToCook, KapfClient, PutRemainingAmountRiceRequest,
	RcOperationStatus, RcRemainingAmountRice, RiceBowl, RiceType, AUTH0_CLIENT_ID, AUTH0_DOMAIN,
	DEFAULT_BASE_URL, X_API_KEY,
};
use state::{
	load_state, parse_rice_grams, parse_water_gou, round_water_quarter, save_state, snapshot_diff,
	state_path, Spec, State,
	StoreConfig,
};

/// 硬さオフセット for AX models (app seekbar: max=6, start=3 -> offset in -3..=3).
#[derive(Clone, Debug)]
pub struct Hardness(i64);

impl Hardness {
	pub fn offset(&self) -> i64 {
		self.0
	}
	pub fn label(&self) -> &'static str {
		match self.0 {
			0 => "ふつう",
			d if d > 0 => "かため",
			_ => "やわらか",
		}
	}
}

impl std::str::FromStr for Hardness {
	type Err = anyhow::Error;
	fn from_str(s: &str) -> Result<Self> {
		let v = match s {
			"normal" | "ふつう" => 0,
			"soft" | "やわらか" => -1,
			"hard" | "かため" => 1,
			other => {
				let t = other.to_string();
				if let Some(n) = t.strip_prefix("soft") {
					let lvl: i64 = if n.is_empty() { 1 } else { n.parse()? };
					-lvl
				} else if let Some(n) = t.strip_prefix("hard") {
					let lvl: i64 = if n.is_empty() { 1 } else { n.parse()? };
					lvl
				} else {
					t.parse()?
				}
			}
		};
		if !(-3..=3).contains(&v) {
			bail!("hardness offset must be within -3..=3 (got {v})");
		}
		Ok(Hardness(v))
	}
}

#[derive(Parser)]
#[command(
	name = "suspicious-rice",
	version,
	about = "自動軽量IH炊飯器 Panasonic SR-AX1 炊飯予約 & 状態取得 CLI (KitchenPocket KAPF API / アプリ準拠エンドポイントのみ)",
	after_help = r#"
毎日の使い方:
  suspicious-rice status                             # 米/水の残量と本体の状態
  suspicious-rice reserve now 0.5 h0                 # 今すぐ銀シャリふつう0.5合
  suspicious-rice reserve 0.75 h0 6:30               # 明朝6:30炊き上げ (3つは順不同)
  suspicious-rice cancel                             # 予約取消
  suspicious-rice setremaining --rice 2kg --water 2  # 補充や炊飯後の確定

炊き方 h<ID> (銀シャリは数字がそのまま硬さ):
  -3   銀シャリ やわらか3          0.5〜2.0合  60分
  ...
   0      〃    ふつう                 〃       〃
  ...
   3      〃    かたい3                〃       〃
   4   早炊き                      0.5〜2.0合  45分
   5   カレー用                    0.5〜2.0合  60分
   6   全がゆ                     0.25〜0.5合  70分
   7   5分がゆ                    0.25合のみ   70分
  （全て0.25合単位で指定可能）
  例: 今すぐカレー用0.5合 → reserve now 0.5 h5 / 明朝6:30に銀シャリ1合 → reserve 1 h0 6:30

本体の状態 status_id (status コマンド):
  1   待機中
  2   本体操作中 (本体操作が優先されアプリ/CLIからの送信は不可)
  3   炊飯中 (あと約n分)
  5   炊飯中 (炊き上げ時刻表示)
  6   保温中
  8   お手入れ中
  9   予約中
  10  炊飯中
  11  炊飯完了
  (4=調理中(レシピ)/7=不明 はAX1では未使用)

本体のエラー (statusのerror=true): error_code=<Type><番号> のみ出力 (日本語は出力しない)
  U46 = 水残量不足 「●水タンク内の水が不足しています。→水を補充して、「START」ボタンを押してください。」
  その他の番号 = 本体の表示 / 取扱説明書を参照
  not_enough_water=true = 水タンク不足フラグ / not_enough_rice=true = 米不足フラグ

水の目安: タンク600ml=2合。1合の炊飯で水1合(300ml)消費と換算
  水残量は0.25合単位 (本体の炊飯単位)。--water は0.25合の倍数のみ、表示は0.25合単位に丸め
出力: 標準出力は key=value 行のみ。診断・エラーはstderr。
  サーバエラー時は実行ファイル横の suspicious-rice-error.log に追記されます。
エラー: E302L017-1 = 「他の登録ユーザーが操作中ではありませんか？時間をおいてから再度お試しください。」
  別の端末で操作していた場合に返る。しばらく待ってから再実行すること
エラー: E302L017-2 = 「炊飯器本体の状態を確認してから再度お試しください。」
  本体の状態 (炊飯中・フタ開・エラー表示など) を確認してから再実行すること
"#
)]
struct Cli {
	/// Auth0 access token (通常は state.json の token を使用)
	#[arg(long, global = true)]
	token: Option<String>,
	/// Print request without sending
	#[arg(long, global = true)]
	dry_run: bool,
	/// 設定JSONのパス (default: 実行ファイルと同じディレクトリの suspicious-rice.json)
	#[arg(long, global = true)]
	state_file: Option<PathBuf>,
	/// API base URL override (デバッグビルドのみ・モック試験用)
	#[cfg(debug_assertions)]
	#[arg(long, global = true)]
	base_url: Option<String>,
	/// X-API-Key override (デバッグビルドのみ・モック試験用)
	#[cfg(debug_assertions)]
	#[arg(long, global = true)]
	api_key: Option<String>,

	#[command(subcommand)]
	command: Command,
}

#[derive(Subcommand)]
enum Command {
	/// 炊飯予約
	Reserve {
		/// h<炊き方ID> (-3..7) / now (今すぐ) | HH:MM (炊き上げ完了時刻、10分単位) / 米の量(合)
		#[arg(num_args = 1.., value_name = "h<ID>|now|HH:MM|<合>")]
		args: Vec<String>,
		/// 米の種類 [無洗米] (部分一致 or ID)
		#[arg(long)]
		rice_type: Option<String>,
	},
	/// 炊飯器の状態 + 米残量 + 水残量
	Status,
	/// 対応する米の種類・炊き方の一覧
	Properties,
	/// 炊飯予約のキャンセル
	Cancel,
	/// 残量を記録 (確認は status)
	#[command(name = "setremaining", alias = "set-remaining")]
	SetRemaining {
		/// 米残量 [合/kg/g] (例: 2kg, 0.5)。指定時はクラウドにも設定される
		#[arg(long)]
		rice: Option<String>,
		/// 水残量 [合/ml/L] (0.25合単位。例: 2, 0.5, 600ml, 150ml)
		#[arg(long)]
		water: Option<String>,
		/// 残量表示を停止 (アプリの「残量表示を止める」と同じ。クラウドをnullにしローカルの米基準も削除)
		#[arg(long)]
		clear: bool,
	},
	/// 設定の表示 / suspicious-rice.json の削除
	Config {
		#[command(subcommand)]
		action: ConfigAction,
	},
}

#[derive(Subcommand, Clone)]
enum ConfigAction {
	/// 現在の設定を表示 (トークンは先頭のみ表示)
	Show,
	/// suspicious-rice.json を削除する (トークン・デバイス・残量スナップショット全て消える)
	Reset,
}

static ERROR_LOG: OnceLock<PathBuf> = OnceLock::new();

fn error_log_path() -> PathBuf {
	ERROR_LOG.get().cloned().unwrap_or_else(|| {
		std::env::current_exe()
			.ok()
			.and_then(|e| e.parent().map(|d| d.to_path_buf()))
			.unwrap_or_else(|| PathBuf::from("."))
			.join("suspicious-rice-error.log")
	})
}

/// サーバからエラーが返ったとき、そのJSONをエラーログ (JSONL) に追記する
fn log_api_error(endpoint: &str, status: u16, body: &str, request: Option<&serde_json::Value>) {
	let entry = serde_json::json!({
		"timestamp": now_rfc3339(),
		"endpoint": endpoint,
		"status": status,
		"response": serde_json::from_str::<serde_json::Value>(body)
			.unwrap_or_else(|_| serde_json::Value::String(body.to_string())),
		"request": request.cloned().unwrap_or(serde_json::Value::Null),
	});
	if let Ok(mut f) = std::fs::OpenOptions::new()
		.create(true)
		.append(true)
		.open(error_log_path())
	{
		use std::io::Write;
		let _ = writeln!(f, "{entry}");
	}
}

fn now_rfc3339() -> String {
	chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn body_str(body: &str) -> String {
	if body.len() > 800 {
		format!("{}...", &body[..800])
	} else {
		body.to_string()
	}
}

fn check_http(endpoint: &str, status: u16, body: &str) -> Result<()> {
	if (200..300).contains(&status) {
		return Ok(());
	}
	log_api_error(endpoint, status, body, None);
	let hint = if status == 401 {
		" (access token の期限切れの可能性があります。suspicious-rice-login で再ログインしてください)"
	} else {
		""
	};
	bail!("HTTP {status}{hint}: {}", body_str(body))
}

/// expires_in[秒] → 期限時刻 (実際より5分早い余裕値) のRFC3339文字列
fn expires_at_string(expires_in_secs: i64) -> String {
	use chrono::TimeZone;
	let margin = 300i64;
	let at = chrono::Local::now() + chrono::Duration::seconds((expires_in_secs - margin).max(60));
	chrono::Local
		.from_local_datetime(&at.naive_local())
		.single()
		.map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
		.unwrap_or_else(|| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// 保存済み refresh_token で access token を更新し state に反映する
fn do_token_refresh(cfg: &mut StoreConfig) -> Result<String> {
	let domain = cfg.auth0_domain.clone().unwrap_or_else(|| AUTH0_DOMAIN.to_string());
	let rt = cfg
		.refresh_token
		.clone()
		.context("refresh_token が suspicious-rice.json に保存されていません")?;
	let body = serde_json::json!({
		"grant_type": "refresh_token",
		"client_id": AUTH0_CLIENT_ID,
		"refresh_token": rt,
	});
	let tokens = auth0_request_token(&domain, body).with_context(|| {
		"refresh_token が失効している可能性があります。suspicious-rice-login で再ログインしてください"
	})?;
	cfg.token = Some(tokens.access_token.clone());
	if let Some(new_rt) = tokens.refresh_token {
		cfg.refresh_token = Some(new_rt);
	}
	cfg.token_expires_at = tokens.expires_in_secs.map(expires_at_string);
	Ok(tokens.access_token)
}

/// トークンを解決する (suspicious-rice.json が唯一の情報源。期限切れなら refresh_token で自動更新して保存)
fn ensure_fresh_token(state: &mut State, spath: &Path) -> Result<String> {
	let cfg = state.config.get_or_insert_with(Default::default);
	let has_token = cfg.token.as_deref().map(|t| !t.is_empty()).unwrap_or(false);
	let expired = cfg
		.token_expires_at
		.as_deref()
		.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
		.map(|dt| chrono::Local::now() >= dt.with_timezone(&chrono::Local))
		.unwrap_or(false);

	if (!has_token || expired) && cfg.refresh_token.is_some() {
		match do_token_refresh(cfg) {
			Ok(new_token) => {
				save_state(spath, state)
					.with_context(|| format!("更新したトークンを {} に保存できません", spath.display()))?;
				return Ok(new_token);
			}
			Err(e) => {
				if has_token {
					eprintln!("warn: トークンの自動更新に失敗: {e:#}");
				} else {
					return Err(e);
				}
			}
		}
	} else if expired {
		eprintln!("warn: access token が期限切れの可能性があります (refresh_tokenがあれば次回自動更新されます)");
	}

	if has_token {
		return Ok(cfg.token.clone().expect("token"));
	}
	bail!(
		"トークンがありません。suspicious-rice-login でログインするか、{} を手動で用意してください",
		spath.display()
	)
}

/// 設定の解決。base_url / api_key の上書き (CLI引数・json) はデバッグビルドのみで有効
/// (リリースビルドはAPK埋め込みの正式値のみ使用する)
fn resolve_client_config(cli: &Cli, state: &State) -> (String, String, Spec) {
	let cfg = state.config.clone().unwrap_or_default();
	#[cfg(debug_assertions)]
	let overrides = (cli.base_url.clone(), cli.api_key.clone());
	#[cfg(not(debug_assertions))]
	let overrides: (Option<String>, Option<String>) = {
		let _ = cli;
		(None, None)
	};
	let (cli_base, cli_key) = overrides;
	let base = cli_base
		.or(cfg.base_url)
		.unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
	let api_key = cli_key.or(cfg.api_key).unwrap_or_else(|| X_API_KEY.to_string());
	let spec = cfg.spec.clone().unwrap_or_default();
	(base, api_key, spec)
}

/// クライアント構築 (必要ならトークンを自動更新して保存する)
fn make_client(cli: &Cli, state: &mut State, spath: &Path) -> Result<(KapfClient, Spec)> {
	let token = ensure_fresh_token(state, spath)?;
	let (base, api_key, spec) = resolve_client_config(cli, state);
	Ok((KapfClient::new(&base, &token, &api_key)?, spec))
}

/// applianceId の解決: suspicious-rice.json に保存したデバイスのみを使う
fn resolve_appliance_id(state: &State) -> Result<String> {
	state
		.device
		.as_ref()
		.filter(|d| !d.appliance_id.is_empty())
		.map(|d| d.appliance_id.clone())
		.with_context(|| {
			"デバイスが未選択です。suspicious-rice-login でログインして suspicious-rice.json を用意してください"
		})
}

fn get_status(client: &KapfClient, appliance_id: &str) -> Result<RcOperationStatus> {
	let (status, body) = client.post(
		"rc/devices/properties/operationStatus",
		&ApplianceIdRequest {
			applianceId: appliance_id.to_string(),
		},
	)?;
	check_http("rc/devices/properties/operationStatus", status, &body)?;
	parse_json(status, &body)
}

fn get_properties(client: &KapfClient, appliance_id: &str) -> Result<CookingPropertiesEntity> {
	let (status, body) = client.post(
		"rc/products/cooking-properties",
		&ApplianceIdRequest {
			applianceId: appliance_id.to_string(),
		},
	)?;
	check_http("rc/products/cooking-properties", status, &body)?;
	parse_json(status, &body)
}

fn parse_time(s: &str) -> Result<String> {
	let (h, m) = s
		.split_once(':')
		.ok_or_else(|| anyhow::anyhow!("timeは HH:MM 形式で指定してください (例: 07:30)"))?;
	let h: i64 = h.trim().parse().context("hour が不正です")?;
	let m: i64 = m.trim().parse().context("minute が不正です")?;
	if !(0..24).contains(&h) {
		bail!("hour は 0-23 で指定してください: {h}");
	}
	if !(0..60).contains(&m) {
		bail!("minute は 0-59 で指定してください: {m}");
	}
	if m % 10 != 0 {
		let down = format!("{h:02}:{:02}", (m / 10) * 10);
		let up = if m > 50 {
			// 繰り上げで時が進む場合は日をまたがせないよう 23:59 以外は時を進める
			if h == 23 {
				bail!("time は10分単位で指定してください: {s} (前後は {down} と 00:00)");
			}
			format!("{:02}:{:02}", h + 1, 0)
		} else {
			format!("{h:02}:{:02}", (m / 10) * 10 + 10)
		};
		bail!("time は10分単位で指定してください: {s} (前後は {down} と {up})");
	}
	Ok(format!("{h:02}:{m:02}"))
}

/// reserve の位置引数3つ (順不同) を分類する。
/// h<ID> = 炎き方 / now|HH:MM = 今すぐ|炊き上げ完了時刻 / 数値 = 米の量(合)。
/// 3つとも必須。「now」を明示しないと炊飯が始まらない設計 (誤確定による即炊飯防止)
fn parse_reserve_args(args: &[String], rice_type: Option<String>) -> Result<ReserveParams> {
	if args.len() != 3 {
		bail!(
			"3つ指定してください (順不同): now|HH:MM / 米の量(合) / h<炊き方ID>。例: reserve now 0.5 h0"
		);
	}
	let (mut time, mut volume, mut how) = (None, None, None);
	for a in args {
		if a == "now" {
			if time.is_some() {
				bail!("時刻が2回指定されています: {a}");
			}
			time = Some("now");
		} else if let Some(h) = a.strip_prefix('h') {
			if how.is_some() {
				bail!("炊き方が2回指定されています: {a}");
			}
			parse_local_how(h)?;
			how = Some(h);
		} else if a.contains(':') {
			if time.is_some() {
				bail!("時刻が2回指定されています: {a}");
			}
			parse_time(a)?;
			time = Some(a);
		} else if let Ok(v) = a.parse::<f64>() {
			if volume.is_some() {
				bail!("米の量が2回指定されています: {a}");
			}
			volume = Some(v);
		} else {
			bail!(
				"'{a}' を解釈できません。now|HH:MM (10分単位) / 米の量(合) / h<炊き方ID> (-3..7)のいずれかで指定してください。例: reserve now 0.5 h0"
			);
		}
	}
	Ok(ReserveParams {
		time: time.filter(|t| *t != "now").map(|t| t.to_string()),
		volume: volume.unwrap(),
		how: how.map(|h| h.to_string()),
		rice_type,
	})
}

/// ローカルの --how ID を (howToCookId, 硬さ) に変換する
/// -3..=3 → 銀シャリ(howToCookId=1) + 硬さ (数字がそのまま硬さ)
/// 4=早炊き(20) 5=カレー用(24) 6=全がゆ(40) 7=5分がゆ(41)
fn parse_local_how(s: &str) -> Result<(i64, Option<i64>)> {
	let id: i64 = s.trim().parse().with_context(|| {
		format!("--how '{s}' を解釈できません (-3..7 の整数: -3..3=銀シャリ(硬さ), 4=早炊き, 5=カレー用, 6=全がゆ, 7=5分がゆ)")
	})?;
	match id {
		-3..=3 => Ok((1, Some(id))),
		4 => Ok((20, None)),
		5 => Ok((24, None)),
		6 => Ok((40, None)),
		7 => Ok((41, None)),
		_ => bail!("--how {id} は不明です (-3..7: -3..3=銀シャリ(硬さ), 4=早炊き, 5=カレー用, 6=全がゆ, 7=5分がゆ)"),
	}
}

/// 炊き方の選択: (riceType, howToCook) の組を返す
/// - --how / --rice-type は ID または名前の部分一致
/// - --how が別の米の種類に属する場合は米の種類も切り替える (例: --how カレー)
/// - 省略時は炊飯器の現在設定
fn select_cooking(
	props: &CookingPropertiesEntity,
	sel_rice: &Option<String>,
	sel_how: &Option<String>,
	status: &RcOperationStatus,
) -> Result<(RiceType, HowToCook)> {
	let types = props
		.riceTypes
		.clone()
		.filter(|v| !v.is_empty())
		.context("cooking-properties に riceTypes がありません")?;

	let find_type = |sel: &str| -> Option<RiceType> {
		if let Ok(id) = sel.parse::<i64>() {
			if let Some(t) = types.iter().find(|t| t.id == Some(id)) {
				return Some(t.clone());
			}
		}
		types
			.iter()
			.find(|t| t.name.as_deref().map(|n| n.contains(sel)).unwrap_or(false))
			.cloned()
	};

	let mut rice = match sel_rice {
		Some(s) => find_type(s).with_context(|| {
			format!(
				"rice_type '{s}' が見つかりません。対応: {:?}",
				types.iter().map(|t| (t.id, t.name.clone())).collect::<Vec<_>>()
			)
		})?,
		None => {
			let cur = status
				.cookingProperties
				.as_ref()
				.and_then(|c| c.riceTypeId)
				.and_then(|id| types.iter().find(|t| t.id == Some(id)).cloned());
			cur.unwrap_or_else(|| types[0].clone())
		}
	};

	let find_how_in = |rice: &RiceType, sel: &str| -> Option<HowToCook> {
		let cooks = rice.howToCooks.as_ref()?;
		if let Ok(id) = sel.parse::<i64>() {
			if let Some(c) = cooks.iter().find(|c| c.id == Some(id)) {
				return Some(c.clone());
			}
		}
		cooks
			.iter()
			.find(|c| c.name.as_deref().map(|n| n.contains(sel)).unwrap_or(false))
			.cloned()
	};

	let how = if let Some(sel) = sel_how {
		if let Some(c) = find_how_in(&rice, sel) {
			c
		} else {
			let hit = types.iter().find_map(|t| {
				find_how_in(t, sel).map(|c| {
					rice = t.clone();
					c
				})
			});
			hit.with_context(|| {
				format!(
					"how '{sel}' が見つかりません。対応: {:?}",
					types
						.iter()
						.flat_map(|t| t.howToCooks.clone().unwrap_or_default())
						.map(|c| (c.id, c.name.clone()))
						.collect::<Vec<_>>()
				)
			})?
		}
	} else {
		let cur_id = status.cookingProperties.as_ref().and_then(|c| c.howToCookId);
		let cooks = rice.howToCooks.clone().unwrap_or_default();
		let c = cur_id
			.and_then(|cid| cooks.iter().find(|c| c.id == Some(cid)))
			.or_else(|| cooks.iter().find(|c| c.reservationEnable.unwrap_or(false)))
			.or_else(|| cooks.first())
			.cloned()
			.with_context(|| format!("riceType {:?} に howToCooks がありません", rice.name))?;
		c
	};
	Ok((rice, how))
}

fn validate(how: &HowToCook, volume: f64, hardness: &Hardness, reserve: bool) -> Result<()> {
	if reserve && !how.reservationEnable.unwrap_or(false) {
		bail!("炊き方 {:?} は予約に対応していません (即炊飯のみ)", how.name);
	}
	if let (Some(min), Some(max)) = (how.riceVolumeMin, how.riceVolumeMax) {
		if volume < min || volume > max {
			bail!("volume {volume} 合は対応範囲 [{min}, {max}] 外です (炊き方: {:?})", how.name);
		}
	}
	if let (Some(min), Some(max)) = (how.waterVolumeMin, how.waterVolumeMax) {
		let w = hardness.offset();
		if w < min || w > max {
			bail!(
				"硬さ {w} は対応範囲 [{min}, {max}] 外です (炊き方: {:?})。--how 1 (ふつう) を試してください",
				how.name
			);
		}
	}
	Ok(())
}

struct CloudRice {
	ratio_pct: Option<f64>,
	grams: Option<f64>,
	message: Option<String>,
}

/// POST rc/products/remaining-amounts/rice (アプリと同一の取得リクエスト)
fn fetch_cloud_rice(client: &KapfClient, appliance_id: &str, spec: &Spec) -> Result<CloudRice> {
	let (status, body) = client.post(
		"rc/products/remaining-amounts/rice",
		&ApplianceIdRequest {
			applianceId: appliance_id.to_string(),
		},
	)?;
	check_http("rc/products/remaining-amounts/rice", status, &body)?;
	let ent: RcRemainingAmountRice = parse_json(status, &body)?;
	let grams = ent
		.remainingAmount
		.map(|a| a as f64)
		.or_else(|| ent.remainingAmountRatio.map(|r| spec.ratio_to_rice_g(r)));
	Ok(CloudRice {
		ratio_pct: ent.remainingAmountRatio,
		grams,
		message: ent.message,
	})
}

type Fields = Vec<(&'static str, serde_json::Value)>;

fn s_field(v: &str) -> serde_json::Value {
	// 改行は key=value 形式 (= のない行) を壊すので \n リテラルに置換する
	serde_json::Value::String(v.replace('\n', "\\n"))
}

fn emit(fields: Fields) {
	for (k, v) in fields {
		match v {
			serde_json::Value::Null => {}
			serde_json::Value::String(s) => println!("{k}={s}"),
			other => println!("{k}={other}"),
		}
	}
}


/// 409 E302L017 はメッセージが2種類ある。対応関係はハードコード済み (usage で案内):
///   E302L017-1 = 「他の登録ユーザーが操作中ではありませんか？時間をおいてから再度お試しください。」
///   E302L017-2 = 「炊飯器本体の状態を確認してから再度お試しください。」
/// E302L017 でもどちらでもないメッセージは想定外 → エラーログにJSONを記録して元のエラーを返す
fn classify_conflict_409(e: &anyhow::Error) -> Option<&'static str> {
	let msg = format!("{e:#}");
	if !(msg.contains("409") && msg.contains("E302L017")) {
		return None;
	}
	if msg.contains("他の登録ユーザー") {
		Some("E302L017-1")
	} else if msg.contains("炊飯器本体の状態") {
		Some("E302L017-2")
	} else {
		None
	}
}

/// 一時的なエラー (本体ハートビート非同期 / 他クライアント操作中) のとき、
/// ハートビート周期 (45秒) を考慮して15秒→30秒→45秒で自動リトライする。
/// リトライ完了後:
///   - 409 E302L017 (操作中) → "E302L017-1" を返す
///   - 409 E302L017 (本体状態確認) → "E302L017-2" を返す
///   - 想定外の E302L017 → エラーログに記録して元のエラーを返す
///   - その他 → エラーをそのまま返す
fn retry_on_transient<T, F>(mut f: F) -> Result<T>
where
	F: FnMut() -> Result<T>,
{
	let mut attempts = 0u32;
	loop {
		match f() {
			Ok(v) => return Ok(v),
			Err(e) => {
				let msg = format!("{e:#}");
				let transient = ["HTTP 400", "HTTP 409", "HTTP 5", "E302L003", "E302L016"]
					.iter()
					.any(|p| msg.contains(p));
				if transient && attempts < 3 {
					attempts += 1;
					let wait = 15u64 * attempts as u64; // 15秒 → 30秒 → 45秒
					eprintln!("warn: retry in {wait}s ({attempts}/3)");
					std::thread::sleep(std::time::Duration::from_secs(wait));
				} else if let Some(code) = classify_conflict_409(&e) {
					bail!("{code}");
				} else {
					return Err(e);
				}
			}
		}
	}
}

struct ReserveParams {
	time: Option<String>,
	volume: f64,
	how: Option<String>,
	rice_type: Option<String>,
}

fn cmd_reserve(cli: &Cli, p: ReserveParams) -> Result<()> {
	let reservation_time = match &p.time {
		Some(t) => Some(parse_time(t)?),
		None => None,
	};

	let spath = state_path(&cli.state_file)?;
	let mut state = load_state(&spath)?;

	if cli.dry_run {
		let rice_type_id = match &p.rice_type {
			Some(s) => Some(s.parse::<i64>().context("dry-run時の rice_type は数値IDで指定してください")?),
			None => None,
		};
		let (how_id, hard) = match &p.how {
			Some(s) => {
				let (id, h) = parse_local_how(s)?;
				(Some(id), h)
			}
			None => (None, None),
		};
		let req = CookingRequest {
			favoriteNo: None,
			applianceId: state.device.as_ref().map(|d| d.appliance_id.clone()),
			sessionId: Some(new_session_id()),
			riceTypeId: rice_type_id,
			riceBrandId: None,
			riceBowl: None,
			howToCookId: how_id,
			volume: Some(p.volume),
			waterVolume: Some(hard.unwrap_or(0)),
			reservationTime: reservation_time.clone(),
			registration: Some(false),
		};
		println!(
			"{}",
			serde_json::to_string(&req).context("リクエストのシリアライズに失敗")?
		);
		println!("DRY-RUN SUCCESS");
		return Ok(());
	}

	let (client, _spec) = make_client(cli, &mut state, &spath)?;
	let appliance_id = resolve_appliance_id(&state)?;

	let st = retry_on_transient(|| get_status(&client, &appliance_id))?;
	if let Some(e) = &st.errorInfo {
		bail!(
			"炊飯器でエラーが発生しています (error_code={}{}={:?}) (reserve を中断)",
			e.deviceErrorType.clone().unwrap_or_default(),
			e.deviceErrorNumber.clone().map(|n| n.to_string()).unwrap_or_default(),
			e.deviceErrorNumber
		);
	}
	if st.isChildLock == Some(true) {
		bail!("チャイルドロック中です");
	}

	let props = retry_on_transient(|| get_properties(&client, &appliance_id))?;
	// --how のローカルIDを (howToCookId, 硬さ) に変換
	let (how_id, hardness) = match &p.how {
		Some(s) => {
			let (id, h) = parse_local_how(s)?;
			(Some(id.to_string()), h)
		}
		None => (None, None),
	};
	let (rice, how) = select_cooking(&props, &p.rice_type, &how_id, &st)?;
	let h = Hardness(hardness.unwrap_or(0));
	validate(&how, p.volume, &h, reservation_time.is_some())?;

	// アプリ準拠: 硬さ (waterVolumeオフセット) を受け付けるのは
	// waterVolume範囲を持つ炊き方 (銀シャリ～ふつう) のみ。
	let water_volume = if how.water_volume_range().is_some() {
		Some(h.offset())
	} else {
		Some(0) // 硬さ指定不可の炊き方 (カレー用/おかゆ等) でも waterVolume=0 を送る
	};


	// アプリ準拠: 炊飯メモリ (favorite) から favoriteNo/riceBowl を転記する
	let fav = retry_on_transient(|| get_favorite(&client, &appliance_id))
		.ok()
		.flatten();
	let (favorite_no, rice_bowl) = match &fav {
		Some(f) => (f.favoriteNo, f.riceBowl.clone().unwrap_or_default()),
		None => (None, RiceBowl::default()),
	};

	let req = CookingRequest {
		applianceId: Some(appliance_id.clone()),
		sessionId: Some(new_session_id()),
		riceTypeId: rice.id,
		riceBrandId: st.cookingProperties.as_ref().and_then(|c| c.riceBrandId),
		howToCookId: how.id,
		favoriteNo: favorite_no,
		volume: Some(p.volume),
		riceBowl: Some(rice_bowl),
		waterVolume: water_volume,
		reservationTime: reservation_time.clone(),
		registration: Some(false),
	};

	let ep = "rc/devices/actions/cooking";
	let (status, body) = retry_on_transient(|| client.post(ep, &req))?;
	if let Err(e) = check_http(ep, status, &body) {
		log_api_error(ep, status, &body, Some(&serde_json::to_value(&req).unwrap_or_default()));
		eprintln!(
			"送信したリクエスト: {}",
			serde_json::to_string(&req).unwrap_or_default()
		);
		return Err(e);
	}
	if cli.dry_run {
		println!("{}", serde_json::to_string(&req).unwrap_or_default());
	}

	if cli.dry_run {
		println!("{}", serde_json::to_string(&req).unwrap_or_default());
	}

	let mut fields: Fields = vec![("result", s_field("ok"))];
	match &reservation_time {
		Some(t) => {
			fields.push(("kind", s_field("reservation")));
			fields.push(("finish_time", s_field(t)));
		}
		None => fields.push(("kind", s_field("immediate"))),
	}
	fields.push(("volume_gou", serde_json::json!(p.volume)));
	if let Some(n) = &rice.name {
		fields.push(("rice_type", s_field(n)));
	}
	if let Some(n) = &how.name {
		fields.push(("how_to_cook", s_field(n)));
	}
	emit(fields);
	Ok(())
}

fn cmd_status(cli: &Cli) -> Result<()> {
	let spath = state_path(&cli.state_file)?;
	let mut state = load_state(&spath)?;
	let (client, spec) = make_client(cli, &mut state, &spath)?;
	let appliance_id = resolve_appliance_id(&state)?;

	let st = get_status(&client, &appliance_id)?;
	let cloud = fetch_cloud_rice(&client, &appliance_id, &spec)?;
	let diff = snapshot_diff(&state, cloud.grams.unwrap_or(0.0), &spec);

	// 機器固有の識別子 (applianceId等) は出力しない (デバッグ用には state.json / error log を参照)
	let mut fields: Fields = vec![];
	if let Some(s) = &st.status {
		// 状態名 (s.name) は出力しない。status_id の意味は usage 参照
		if let Some(id) = s.id {
			fields.push(("status_id", serde_json::json!(id)));
		}
	}
	if let Some(t) = &st.time {
		fields.push(("time", s_field(t)));
	}
	fields.push(("error", serde_json::json!(st.errorInfo.is_some())));
	if let Some(e) = &st.errorInfo {
		// 日本語 (error_title/error_message) は出力しない。意味は usage 参照
		// error_code = deviceErrorType + deviceErrorNumber (例: U46 = 水残量不足)
		if let Some(n) = &e.deviceErrorNumber {
			fields.push(("error_code", s_field(&format!(
				"{}{}",
				e.deviceErrorType.clone().unwrap_or_default(),
				n
			))));
		}
	}
	fields.push(("child_lock", serde_json::json!(st.isChildLock == Some(true))));
	fields.push((
		"not_enough_rice",
		serde_json::json!(st.notEnoughRice == Some(true)),
	));
	fields.push((
		"not_enough_water",
		serde_json::json!(st.notEnoughWater == Some(true)),
	));
	if let Some(c) = &st.cookingProperties {
		if let Some(n) = &c.courseName {
			fields.push(("cooking_course", s_field(n)));
		}
		if let Some(v) = c.volume {
			fields.push(("cooking_volume_gou", serde_json::json!(v)));
		}
	}

	if let Some(grams) = cloud.grams {
		let gou = spec.rice_g_to_gou(grams);
		let ratio = cloud
			.ratio_pct
			.unwrap_or_else(|| grams / spec.rice_tank_g * 100.0);
		fields.push(("rice_percent", serde_json::json!(ratio)));
		fields.push(("rice_gou", serde_json::json!(gou)));
		fields.push(("rice_g", serde_json::json!(grams)));
		// 既定メッセージは当たり前なので出さない (クラウドが別のメッセージを返したときのみ出す)
		if let Some(m) = &cloud.message {
			if !m.is_empty()
				&& m != "炊いたごはんの量に応じて補充のタイミングをお知らせします。"
			{
				fields.push(("rice_message", s_field(m)));
			}
		}
	} else {
		fields.push(("rice_error", s_field("クラウドに未設定 / 残量表示停止中")));
	}

	// 水残量: スナップショットに炊飯差分 (米1合の消費=水1合) を反映した推定値
	let water_display = diff.water_gou_estimated.or(state.water_gou);
	fields.push(("water_estimated", serde_json::json!(diff.water_delta_gou.is_some())));
	if let Some(w) = water_display {
		// 本体は0.25合単位でしか炊けないため、表示は0.25合単位に丸める (スナップショットは変更しない)
		let w = round_water_quarter(w);
		let ml = w * spec.water_ml_per_gou();
		let pct = if spec.water_tank_gou > 0.0 {
			w / spec.water_tank_gou * 100.0
		} else {
			0.0
		};
		fields.push(("water_percent", serde_json::json!(pct)));
		fields.push(("water_gou", serde_json::json!(w)));
		fields.push(("water_ml", serde_json::json!(ml)));
		fields.push(("water_low", serde_json::json!(w <= 0.3)));
	} else {
		fields.push(("water_low", serde_json::json!(false)));
	}
	if let Some(u) = &state.updated_at {
		fields.push(("last_setremaining", s_field(u)));
	}

	// 炊飯中: 本体は米・水を計量して釜へ移しており、タンクからは既に減っている。
	// クラウドの減算は完了時のようなので、炊飯量から「炊飯後の残量」を導出表示する
	// (スナップショット更新もクラウド送信もしない読み取り情報からの導出値)。
	let cooking = st
		.status
		.as_ref()
		.and_then(|s| s.name.as_deref())
		.map(|n| n.contains("炊飯"))
		.unwrap_or(false);
	fields.push(("cooking", serde_json::json!(cooking)));
	if cooking {
		let cooking_gou = st.cookingProperties.as_ref().and_then(|c| c.volume);
		if let Some(vol) = cooking_gou {
			if let Some(g) = cloud.grams {
				let after = (g - vol * spec.gou_grams).max(0.0);
				fields.push(("rice_after_percent", serde_json::json!(after / spec.rice_tank_g * 100.0)));
				fields.push(("rice_after_gou", serde_json::json!(after / spec.gou_grams)));
				fields.push(("rice_after_g", serde_json::json!(after)));
			}
			let water_after = water_display.map(|w| (w - vol).max(0.0));
			if let Some(w) = water_after {
				let ml = w * spec.water_ml_per_gou();
				fields.push(("water_after_percent", serde_json::json!(w / spec.water_tank_gou * 100.0)));
				fields.push(("water_after_gou", serde_json::json!(w)));
				fields.push(("water_after_ml", serde_json::json!(ml)));
			}
		}
	}
	emit(fields);

	// error=true / error_code としてすでに出力済みなので、重複する ERROR 行は出さない
	if st.isChildLock == Some(true) {
		bail!("チャイルドロック中です");
	}
	Ok(())
}

fn cmd_properties(cli: &Cli) -> Result<()> {
	let spath = state_path(&cli.state_file)?;
	let mut state = load_state(&spath)?;
	let (client, _spec) = make_client(cli, &mut state, &spath)?;
	let appliance_id = resolve_appliance_id(&state)?;
	let props = get_properties(&client, &appliance_id)?;

	let mut fields: Fields = vec![];
	if let Some(mv) = props.maxVolume {
		fields.push(("max_volume", serde_json::json!(mv)));
	}
	for t in props.riceTypes.unwrap_or_default() {
		if let Some(id) = t.id {
			fields.push(("rice_type_id", serde_json::json!(id)));
		}
		if let Some(n) = &t.name {
			fields.push(("rice_type_name", s_field(n)));
		}
		for c in t.howToCooks.unwrap_or_default() {
			if let Some(n) = &c.name {
				fields.push(("how_name", s_field(n)));
			}
			if let Some(id) = c.id {
				fields.push(("how_id", serde_json::json!(id)));
			}
			if let Some(v) = c.riceVolumeMin {
				fields.push(("how_volume_min", serde_json::json!(v)));
			}
			if let Some(v) = c.riceVolumeMax {
				fields.push(("how_volume_max", serde_json::json!(v)));
			}
			if let Some(v) = c.waterVolumeMin {
				fields.push(("how_water_min", serde_json::json!(v)));
			}
			if let Some(v) = c.waterVolumeMax {
				fields.push(("how_water_max", serde_json::json!(v)));
			}
			if let Some(v) = c.reservationEnable {
				fields.push(("how_reservation", serde_json::json!(v)));
			}
			if let Some(v) = c.scheduledTime {
				fields.push(("how_time_min", serde_json::json!(v)));
			}
		}
	}
	emit(fields);
	Ok(())
}

fn cmd_cancel(cli: &Cli) -> Result<()> {
	let spath = state_path(&cli.state_file)?;
	let mut state = load_state(&spath)?;
	if cli.dry_run {
		let req = ApplianceSessionIdRequest {
			applianceId: state.device.as_ref().map(|d| d.appliance_id.clone()).unwrap_or_default(),
			sessionId: new_session_id(),
		};
		println!("POST {}rc/devices/actions/reservationCancel", resolve_client_config(cli, &state).0);
		println!("{}", serde_json::to_string_pretty(&req)?);
		println!("DRY-RUN SUCCESS");
		return Ok(());
	}
	let (client, _spec) = make_client(cli, &mut state, &spath)?;
	let appliance_id = resolve_appliance_id(&state)?;
	let ep = "rc/devices/actions/reservationCancel";
	let req = ApplianceSessionIdRequest {
		applianceId: appliance_id,
		sessionId: new_session_id(),
	};
	let (status, body) = client.post(ep, &req)?;
	check_http(ep, status, &body)?;
	emit(vec![("result", s_field("ok"))]);
	Ok(())
}

fn cmd_set_remaining(cli: &Cli, rice: &Option<String>, water: &Option<String>, clear: bool) -> Result<()> {
	let spath = state_path(&cli.state_file)?;
	let mut state = load_state(&spath)?;
	let (_, _, spec) = resolve_client_config(cli, &state);
	if clear && (rice.is_some() || water.is_some()) {
		bail!("--clear と --rice/--water は同時に指定できません");
	}
	if !clear && rice.is_none() && water.is_none() {
		bail!("--rice / --water / --clear のいずれかを指定してください");
	}
	// --water は0.25合単位のみ (dry-runでも検証する)
	let set_water_gou = match water {
		Some(w) => Some(parse_water_gou(w, &spec)?),
		None => None,
	};

	let prev_rice_g = state.rice_g;
	let prev_water_gou = state.water_gou;

	let (client, _spec) = make_client(cli, &mut state, &spath)?;
	let appliance_id = resolve_appliance_id(&state)?;
	let ep = "rc/products/remaining-amounts/rice";

	// スナップショットは米と水の整合した組で書くため、現在のクラウドの米残量が必要。
	// (--rice と --water を両方指定した場合は推論不要なので取得しない)
	let mut cloud_rice_g: Option<f64> = None;
	let both_set = rice.is_some() && water.is_some();
	if !both_set {
		let cloud = fetch_cloud_rice(&client, &appliance_id, &spec).with_context(|| {
			"スナップショットは米と水の組で更新するため、現在のクラウドの米残量が必要です。再試行するか --rice も指定してください"
		})?;
		cloud_rice_g = cloud.grams;
		if cloud_rice_g.is_none() {
			bail!("クラウドの米残量が取得できません (残量表示が停止している可能性があります)");
		}
	}

	// PUT: 米 (--rice) または clear (null)
	let put_amount: Option<i64> = if clear {
		None
	} else {
		rice.as_ref()
			.map(|r| parse_rice_grams(r, &spec).map(|g| g.round().clamp(0.0, spec.rice_tank_g) as i64))
			.transpose()?
	};
	if cli.dry_run {
		println!("PUT {}{ep}", resolve_client_config(cli, &state).0);
		println!(
			"{}",
			serde_json::to_string_pretty(&PutRemainingAmountRiceRequest {
				applianceId: state.device.as_ref().map(|d| d.appliance_id.clone()).unwrap_or_default(),
				remainingAmount: put_amount,
			})?
		);
		println!("DRY-RUN SUCCESS");
		return Ok(());
	}
	if let Some(amount) = put_amount {
		let (status, body) = client.put(
			ep,
			&PutRemainingAmountRiceRequest {
				applianceId: appliance_id,
				remainingAmount: Some(amount),
			},
		)?;
		check_http(ep, status, &body)?;
	}

	// スナップショット合成 (米と水の整合した組)
	let set_rice_g = put_amount.map(|a| a as f64); // PUT済みの丸め値 (--clear時はNone)
	let (rice_new, water_new, consumed_gou) = state::merge_snapshot(
		prev_rice_g, prev_water_gou, cloud_rice_g, set_rice_g, set_water_gou, &spec,
	);
	if clear {
		// clearは米と水のスナップショットを両方消す
		state.rice_g = None;
		state.water_gou = None;
	} else {
		state.rice_g = rice_new;
		state.water_gou = water_new;
	}
	let now = now_rfc3339();
	state.updated_at = Some(now.clone());
	save_state(&spath, &state)?;

	let mut fields: Fields = vec![("result", s_field("ok"))];
	if clear {
		fields.push(("cleared", serde_json::json!(true)));
	}
	if let Some(g) = state.rice_g {
		fields.push(("rice_g", serde_json::json!(g)));
		fields.push(("rice_gou", serde_json::json!(spec.rice_g_to_gou(g))));
	}
	if let Some(w) = state.water_gou {
		let w = round_water_quarter(w);
		fields.push(("water_gou", serde_json::json!(w)));
		fields.push(("water_ml", serde_json::json!(w * spec.water_ml_per_gou())));
	}
	if let Some(c) = consumed_gou {
		fields.push(("rice_consumed_gou", serde_json::json!(c)));
	}
	if let Some(g) = cloud_rice_g {
		fields.push(("cloud_rice_g", serde_json::json!(g)));
	}
	fields.push(("updated_at", s_field(&now)));
	fields.push(("cloud_pushed", serde_json::json!(put_amount.is_some())));
	emit(fields);
	Ok(())
}

fn cmd_state_reset(cli: &Cli) -> Result<()> {
	let spath = state_path(&cli.state_file)?;
	let removed = spath.exists();
	if removed {
		std::fs::remove_file(&spath).with_context(|| format!("{} を削除できません", spath.display()))?;
	}
	emit(vec![("result", s_field("ok")), ("removed", serde_json::json!(removed))]);
	Ok(())
}

fn cmd_config(cli: &Cli, action: &ConfigAction) -> Result<()> {
	let spath = state_path(&cli.state_file)?;
	let state = load_state(&spath)?;
	match action {
		ConfigAction::Show => {
			let cfg = state.config.clone().unwrap_or_default();
			let mask = |t: &Option<String>| match t {
				Some(t) if t.len() > 16 => format!("{}...", &t[..12]),
				Some(t) => t.clone(),
				None => String::new(),
			};
			let mut fields: Fields = vec![
				("file", s_field(&spath.display().to_string())),
				("api_key_set", serde_json::json!(cfg.api_key.is_some())),
				("base_url_set", serde_json::json!(cfg.base_url.is_some())),
				("token_set", serde_json::json!(cfg.token.is_some())),
				("token_preview", s_field(&mask(&cfg.token))),
				(
					"refresh_token_set",
					serde_json::json!(cfg.refresh_token.is_some()),
				),
				(
					"token_expires_at",
					s_field(cfg.token_expires_at.as_deref().unwrap_or("")),
				),
			];
			// 機器固有の識別子は出力しない (state.json を参照)
			fields.push(("device_selected", serde_json::json!(state.device.is_some())));
			let spec = cfg.spec.unwrap_or_default();
			fields.push(("spec_rice_tank_g", serde_json::json!(spec.rice_tank_g)));
			fields.push(("spec_gou_grams", serde_json::json!(spec.gou_grams)));
			fields.push(("spec_water_tank_gou", serde_json::json!(spec.water_tank_gou)));
			fields.push(("spec_water_tank_ml", serde_json::json!(spec.water_tank_ml)));
			if let Some(r) = state.rice_g {
				fields.push(("snapshot_rice_g", serde_json::json!(r)));
			}
			if let Some(w) = state.water_gou {
				fields.push(("snapshot_water_gou", serde_json::json!(round_water_quarter(w))));
			}
			if let Some(u) = &state.updated_at {
				fields.push(("updated_at", s_field(u)));
			}
			emit(fields);
			Ok(())
		}
		ConfigAction::Reset => cmd_state_reset(cli),
	}
}

fn main() {
	let cli = Cli::parse();
	// エラーログの保存先: 状態jsonと同じディレクトリ
	if let Ok(spath) = state_path(&cli.state_file) {
		let _ = ERROR_LOG.set(spath.with_file_name("suspicious-rice-error.log"));
	}
	let result = match &cli.command {
		Command::Reserve { args, rice_type } => parse_reserve_args(args, rice_type.clone())
			.and_then(|p| cmd_reserve(&cli, p)),
		Command::Status => cmd_status(&cli),
		Command::Properties => cmd_properties(&cli),
		Command::Cancel => cmd_cancel(&cli),
		Command::SetRemaining { rice, water, clear } => {
			cmd_set_remaining(&cli, rice, water, *clear)
		}
		Command::Config { action } => cmd_config(&cli, action),
	};
	if let Err(e) = result {
		eprintln!("ERROR: {e:#}");
		std::process::exit(1);
	}
}

#[cfg(test)]
mod tests_main {
	use super::*;

	#[test]
	fn test_classify_conflict_409() {
		let e1: anyhow::Error = anyhow::anyhow!(
			"HTTP 409: {{\"error\":{{\"code\":\"E302L017\",\"message\":\"他の登録ユーザーが操作中ではありませんか？時間をおいてから再度お試しください。\"}}}}"
		);
		assert_eq!(classify_conflict_409(&e1), Some("E302L017-1"));
		let e2: anyhow::Error = anyhow::anyhow!(
			"HTTP 409: {{\"error\":{{\"code\":\"E302L017\",\"message\":\"炊飯器本体の状態を確認してから再度お試しください。\"}}}}"
		);
		assert_eq!(classify_conflict_409(&e2), Some("E302L017-2"));
		let e3: anyhow::Error = anyhow::anyhow!(
			"HTTP 409: {{\"error\":{{\"code\":\"E302L017\",\"message\":\"UNKNOWN MESSAGE\"}}}}"
		);
		assert_eq!(classify_conflict_409(&e3), None);
		let e4: anyhow::Error = anyhow::anyhow!("HTTP 400: bad request");
		assert_eq!(classify_conflict_409(&e4), None);
	}
}

#[cfg(test)]
mod tests_reserve_args {
	use super::*;

	#[test]
	fn test_parse_reserve_args() {
		// 順不同
		let p = parse_reserve_args(
			&["now".to_string(), "0.5".to_string(), "h0".to_string()],
			None,
		)
		.unwrap();
		assert_eq!(p.time, None);
		assert!((p.volume - 0.5).abs() < 1e-9);
		assert_eq!(p.how.as_deref(), Some("0"));

		let p = parse_reserve_args(
			&["0.75".to_string(), "h0".to_string(), "6:30".to_string()],
			None,
		)
		.unwrap();
		assert_eq!(p.time.as_deref(), Some("6:30"));
		assert!((p.volume - 0.75).abs() < 1e-9);
		assert_eq!(p.how.as_deref(), Some("0"));

		let p = parse_reserve_args(
			&["h5".to_string(), "17:30".to_string(), "0.75".to_string()],
			None,
		)
		.unwrap();
		assert_eq!(p.how.as_deref(), Some("5"));

		// 負の硬さ
		let p = parse_reserve_args(
			&["h-3".to_string(), "now".to_string(), "1".to_string()],
			None,
		)
		.unwrap();
		assert_eq!(p.how.as_deref(), Some("-3"));
		assert_eq!(p.time, None);

		// エラー: 個数 / 重複 / 不明トークン
		assert!(parse_reserve_args(&["now".into(), "0.5".into()], None).is_err());
		assert!(
			parse_reserve_args(&["now".into(), "6:30".into(), "1".into()], None).is_err()
		);
		assert!(parse_reserve_args(&["foo".into(), "0.5".into(), "h0".into()], None).is_err());
		// 10分単位でない時刻
		assert!(parse_reserve_args(&["now".into(), "0.5".into(), "6:33".into()], None).is_err());
	}
}
