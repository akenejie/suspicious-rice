use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const STATE_FILE_NAME: &str = "suspicious-rice.json";

/// 製品仕様 / 換算係数 (suspicious-rice.json の config.spec で上書き可)
/// - 米: クラウド準拠。remainingAmountRatio[%] と remainingAmount[g 0..2000] のみが正式単位。
///   合換算は gou_grams (実測 154.4g/合。公式定義ではなく3回の炊飯実測による換算) による参考表示。
/// - 水: クラウドAPIは存在しないためローカル管理。単位は合 (実測: タンク満タン=2合=600ml、
///   1合=300ml)。炊飯経路 (API/本体直炊き) や炊き方によらず**米1合の消費=水1合の消費**と
///   みなして自動減算する (本体の水は自動計量のため、量はタンク基準の固定換算のみで管理)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Spec {
	pub rice_tank_g: f64,
	/// 実測換算レート: 3回の炊飯実測より 154.4g/合
	/// (0.75合=5.79%、0.5合=3.86%、0.5合=3.85% の減算 — 160g/合は%読み取りの丸めで膨らんだ値)
	pub gou_grams: f64,
	pub water_tank_gou: f64,
	pub water_tank_ml: f64,
}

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

impl Spec {
	pub fn rice_g_to_gou(&self, g: f64) -> f64 {
		if self.gou_grams > 0.0 {
			g / self.gou_grams
		} else {
			g / 154.4
		}
	}

	pub fn gou_to_rice_g(&self, gou: f64) -> f64 {
		if self.gou_grams > 0.0 {
			gou * self.gou_grams
		} else {
			gou * 154.4
		}
	}

	/// クラウドの残量比[%] → 米量[g]
	pub fn ratio_to_rice_g(&self, ratio_pct: f64) -> f64 {
		ratio_pct / 100.0 * self.rice_tank_g
	}

	/// 水の合 → ml (タンク基準: water_tank_ml / water_tank_gou = 実測では300ml/合)
	pub fn water_ml_per_gou(&self) -> f64 {
		if self.water_tank_gou > 0.0 && self.water_tank_ml > 0.0 {
			self.water_tank_ml / self.water_tank_gou
		} else {
			600.0 / 2.0
		}
	}
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoreConfig {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub api_key: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub base_url: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub token: Option<String>,
	/// refresh_token grant 用 (offline_access で発行される)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub refresh_token: Option<String>,
	/// access token の期限 (RFC3339、余裕値: 実際の期限から5分差し引いた時刻)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub token_expires_at: Option<String>,
	/// Auth0ドメイン (既定: auth.digital.panasonic.com)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub auth0_domain: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub spec: Option<Spec>,
}

/// 「特定のアカウント(トークン)の特定の炊飯器」を確定させる情報。
/// applianceId はアカウント毎に発行されるため、トークンと組で保存する。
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub config: Option<StoreConfig>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub device: Option<DeviceInfo>,
	/// 最後に確認したクラウドの米残量 [g] (差分追従の基準)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub rice_g: Option<f64>,
	/// 水残量 [合] (手動管理: setremaining --water でのみ変化する)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub water_gou: Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub updated_at: Option<String>,
}

pub fn state_path(cli_state_file: &Option<PathBuf>) -> Result<PathBuf> {
	if let Some(p) = cli_state_file {
		return Ok(p.clone());
	}
	let exe = std::env::current_exe().context("実行ファイルのパスを取得できません")?;
	let dir = exe.parent().context("実行ファイルのディレクトリを取得できません")?;
	Ok(dir.join(STATE_FILE_NAME))
}

pub fn load_state(path: &Path) -> Result<State> {
	if !path.exists() {
		return Ok(State::default());
	}
	let text = std::fs::read_to_string(path).with_context(|| format!("{} を読み込めません", path.display()))?;
	serde_json::from_str(&text).with_context(|| format!("{} のJSONが不正です", path.display()))
}

pub fn save_state(path: &Path, state: &State) -> Result<()> {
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

/// スナップショットとクラウド値の差分 (表示専用。stateは更新しない — 更新は setremaining のみ)
#[derive(Debug, Default, Clone)]
pub struct SnapshotDiff {
	pub rice_delta_g: Option<f64>,
	/// 米の消費量 [合] (delta < 0 のとき)
	pub consumed_gou: Option<f64>,
	/// 水の推定消費量 [合] (米の消費1合につき水1合、固定レート)
	pub water_delta_gou: Option<f64>,
	/// 差分を適用した場合の推定水残量 [合] (水が未記録の間はNone)
	pub water_gou_estimated: Option<f64>,
	/// 米残量が増えた (補充とみなす)
	pub refilled: bool,
	/// 初回 (スナップショットの米残量が未記録)
	pub initial: bool,
}

/// state (スナップショット) とクラウドの米残量の差分を計算する。
/// **この関数は state を変更しない** — スナップショットの更新は setremaining のみ。
pub fn snapshot_diff(state: &State, rice_g: f64, spec: &Spec) -> SnapshotDiff {
	let mut diff = SnapshotDiff::default();
	match state.rice_g {
		None => {
			diff.initial = true;
		}
		Some(prev) => {
			let delta = rice_g - prev;
			if delta.abs() >= 1e-6 {
				diff.refilled = delta > 0.0;
				diff.rice_delta_g = Some(delta);
				if delta < 0.0 {
					let consumed_gou = -delta / spec.gou_grams;
					diff.consumed_gou = Some(consumed_gou);
					diff.water_delta_gou = Some(-consumed_gou);
				}
			}
		}
	}
	if let Some(wd) = diff.water_delta_gou {
		// 水残量が未記録の間は推定しない (0合と表示すると誤解を招くため)
		diff.water_gou_estimated = state
			.water_gou
			.map(|w| (w + wd).clamp(0.0, spec.water_tank_gou));
	}
	diff
}

// ---------------------------------------------------------------------------
// 単位パーサ (裸の数値は合。kg / g / ml / L はサフィックスで指定)
// ---------------------------------------------------------------------------

fn split_unit(s: &str) -> (&str, &str) {
	let t = s.trim();
	match t.char_indices().rev().find(|(_, c)| c.is_ascii_digit() || *c == '.') {
		Some((i, c)) => t.split_at(i + c.len_utf8()),
		None => t.split_at(0),
	}
}

/// 米の量 → [g]。裸数値 / "合" 付きは合換算、"kg" / "g" はそのまま。
pub fn parse_rice_grams(s: &str, spec: &Spec) -> Result<f64> {
	let (num, unit) = split_unit(s);
	let v: f64 = num
		.trim()
		.parse()
		.with_context(|| format!("米の量 '{s}' を数値として解釈できません"))?;
	match unit.trim() {
		"" | "合" => Ok(spec.gou_to_rice_g(v)),
		"kg" | "Kg" | "KG" => Ok(v * 1000.0),
		"g" | "G" => Ok(v),
		other => anyhow::bail!("米の量の単位 '{other}' は不明です (合 / kg / g が使えます)"),
	}
}

/// 水残量を0.25合単位に丸める (本体は0.25合単位でしか炊けないため)。
/// スナップショット自体は変更せず、表示・換算時にのみ使う。
pub fn round_water_quarter(gou: f64) -> f64 {
	(gou * 4.0).round() / 4.0
}

/// 水の量 → [合]。裸数値 / "合" 付きはそのまま合、"ml" / "L" はタンク基準 (600ml=2合) 換算。
/// 本体は0.25合単位でしか炊けないため、0.25合の倍数のみ受け付ける。
pub fn parse_water_gou(s: &str, spec: &Spec) -> Result<f64> {
	let (num, unit) = split_unit(s);
	let v: f64 = num
		.trim()
		.parse()
		.with_context(|| format!("水の量 '{s}' を数値として解釈できません"))?;
	let ml_per_gou = spec.water_ml_per_gou();
	let gou = match unit.trim() {
		"" | "合" => v,
		"ml" | "ML" | "mL" => v / ml_per_gou,
		"l" | "L" => v * 1000.0 / ml_per_gou,
		other => anyhow::bail!("水の量の単位 '{other}' は不明です (合 / ml / L が使えます)"),
	};
	let q = gou * 4.0;
	if (q - q.round()).abs() > 1e-6 {
		bail!(
			"水残量 '{s}' ({gou:.4}合) は0.25合単位ではありません。0.25合単位で指定してください (例: 2, 0.5, 600ml, 150ml)"
		);
	}
	Ok(gou)
}


/// setremaining のスナップショット合成 (スナップショットは必ず米と水の整合した組で書く):
/// - 米: --rice指定値 > クラウド現在値 (炊飯による減算はクラウドが管理するため)
/// - 水: --water指定値 > 前回の水 - 消費量 (消費 = 前回スナップショットの米 - クラウド現在の米、
///   米1合の消費=水1合の固定レート。クラウドで米が増えていたら補充扱いで消費0)
/// 戻り値: (新しい米残量[g], 新しい水残量[合], 前回からの米消費量[合])
pub fn merge_snapshot(
	prev_rice_g: Option<f64>,
	prev_water_gou: Option<f64>,
	cloud_rice_g: Option<f64>,
	set_rice_g: Option<f64>,
	set_water_gou: Option<f64>,
	spec: &Spec,
) -> (Option<f64>, Option<f64>, Option<f64>) {
	let rice_new = set_rice_g.or(cloud_rice_g);
	let consumed_gou = match (prev_rice_g, cloud_rice_g) {
		(Some(prev), Some(cur)) => Some(((prev - cur) / spec.gou_grams).max(0.0)),
		_ => None,
	};
	let water_new = if let Some(w) = set_water_gou {
		Some(w)
	} else {
		match (prev_water_gou, consumed_gou) {
			// 推論値も0.25合単位に丸めてからスナップショットに書く (本体は0.25合単位でしか炊けない)
			(Some(pw), Some(c)) => Some(round_water_quarter((pw - c).clamp(0.0, spec.water_tank_gou))),
			(Some(pw), None) => Some(round_water_quarter(pw)), // 消費量が確定できない (初回等) → 前回値を維持
			(None, _) => None,
		}
	};
	(rice_new, water_new, consumed_gou)
}

#[cfg(test)]
mod merge_tests {
	use super::*;

	#[test]
	fn test_merge_inferred_water_rounded_to_quarter() {
		// 推論水 0.7519...合 (端数) は 0.75合に丸められてスナップショットに書かれる
		// 前回 米971.2g/水2合、クラウド 米777.7g → 消費 (971.2-777.7)/154.4 = 1.2532...合
		// 推論水 = 2 - 1.2532... = 0.7467... → round → 0.75合
		let spec = Spec::default();
		let (_rice, water, _consumed) = merge_snapshot(
			Some(971.2), Some(2.0), Some(777.7), Some(777.7), None, &spec,
		);
		assert!((water.unwrap() - 0.75).abs() < 1e-9);
	}

	#[test]
	fn test_merge_rice_only_infers_water() {
		// ユーザーの例: 前回スナップショット 米10合(1544g)/水1合、クラウドは9.5合(1466.8g)。
		// --rice 11合(1698.4g) を指定 → 消費0.5合 → 水は1-0.5=0.5合で、新スナップショットは (11合, 0.5合)
		let spec = Spec::default();
		let (rice, water, consumed) = merge_snapshot(
			Some(1544.0), Some(1.0), Some(1466.8), Some(1698.4), None, &spec,
		);
		assert!((rice.unwrap() - 1698.4).abs() < 1e-9);
		assert!((water.unwrap() - 0.5).abs() < 1e-9);
		assert!((consumed.unwrap() - 0.5).abs() < 1e-9);
	}

	#[test]
	fn test_merge_water_only_follows_cloud_rice() {
		// --waterのみ: 米は現在のクラウド値に従う (実ケース: prev 1125.6g/1.2373合、クラウド971.2g、水2合)
		let spec = Spec::default();
		let (rice, water, consumed) = merge_snapshot(
			Some(1125.6), Some(1.2373), Some(971.2), None, Some(2.0), &spec,
		);
		assert_eq!(rice, Some(971.2));
		assert_eq!(water, Some(2.0));
		assert!((consumed.unwrap() - 1.0).abs() < 0.01); // 154.4g/合で1.0合
	}

	#[test]
	fn test_merge_both_set_no_inference() {
		let spec = Spec::default();
		let (rice, water, consumed) = merge_snapshot(
			Some(1600.0), Some(1.0), Some(1520.0), Some(2000.0), Some(2.0), &spec,
		);
		assert_eq!(rice, Some(2000.0));
		assert_eq!(water, Some(2.0));
		assert!(consumed.is_some()); // 計算はされるが使われない
	}

	#[test]
	fn test_merge_first_ever() {
		// 初回 (スナップショットなし): 米=クラウド、水=指定値
		let spec = Spec::default();
		let (rice, water, consumed) = merge_snapshot(
			None, None, Some(971.2), None, Some(2.0), &spec,
		);
		assert_eq!(rice, Some(971.2));
		assert_eq!(water, Some(2.0));
		assert!(consumed.is_none());
	}

	#[test]
	fn test_merge_cloud_refill_between() {
		// 前回からクラウドの米が増えていた (アプリで補充) → 消費0扱いで水は据え置き
		let spec = Spec::default();
		let (rice, water, consumed) = merge_snapshot(
			Some(1000.0), Some(1.0), Some(2000.0), None, None, &spec,
		);
		assert_eq!(rice, Some(2000.0));
		assert_eq!(water, Some(1.0));
		assert_eq!(consumed, Some(0.0));
	}

	#[test]
	fn test_merge_water_clamped_at_zero() {
		// 消費が水残量を超える場合は0で頭打ち
		let spec = Spec::default();
		let (rice, water, _) = merge_snapshot(
			Some(1600.0), Some(0.5), Some(1000.0), Some(1760.0), None, &spec,
		);
		assert_eq!(rice, Some(1760.0));
		assert_eq!(water, Some(0.0));
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_split_unit() {
		assert_eq!(split_unit("13.3"), ("13.3", ""));
		assert_eq!(split_unit("13.3合"), ("13.3", "合"));
		assert_eq!(split_unit("2kg"), ("2", "kg"));
		assert_eq!(split_unit("600ml"), ("600", "ml"));
		assert_eq!(split_unit("0.5L"), ("0.5", "L"));
	}

	#[test]
	fn test_parse_rice() {
		let spec = Spec::default();
		assert!((parse_rice_grams("2kg", &spec).unwrap() - 2000.0).abs() < 1e-9);
		assert!((parse_rice_grams("1900g", &spec).unwrap() - 1900.0).abs() < 1e-9);
		assert!((parse_rice_grams("13.3", &spec).unwrap() - 2053.52).abs() < 1e-9);
		assert!((parse_rice_grams("10合", &spec).unwrap() - 1544.0).abs() < 1e-9);
		assert!(parse_rice_grams("2ton", &spec).is_err());
	}

	#[test]
	fn test_parse_water() {
		let spec = Spec::default();
		// タンク基準: 1合 = 600ml / 2合 = 300ml
		assert!((parse_water_gou("2", &spec).unwrap() - 2.0).abs() < 1e-9);
		assert!((parse_water_gou("600ml", &spec).unwrap() - 2.0).abs() < 1e-9);
		assert!((parse_water_gou("300ml", &spec).unwrap() - 1.0).abs() < 1e-9);
		assert!((parse_water_gou("0.9L", &spec).unwrap() - 3.0).abs() < 1e-9);
		assert!((parse_water_gou("450ml", &spec).unwrap() - 1.5).abs() < 1e-9);
		assert!((parse_water_gou("150ml", &spec).unwrap() - 0.5).abs() < 1e-9);
		// 0.25合の倍数以外は拒否
		assert!(parse_water_gou("500ml", &spec).is_err());
		assert!(parse_water_gou("0.7519430051813474", &spec).is_err());
		assert!(parse_water_gou("0.3", &spec).is_err());
		// round_water_quarter: 0.25合単位への丸め (表示用。スナップショットは変更しない)
		assert!((round_water_quarter(0.7519430051813474) - 0.75).abs() < 1e-9);
		assert!((round_water_quarter(0.875) - 1.0).abs() < 1e-9);
		assert!((round_water_quarter(2.0) - 2.0).abs() < 1e-9);
		assert!((round_water_quarter(0.3) - 0.25).abs() < 1e-9);
		assert!((round_water_quarter(0.1) - 0.0).abs() < 1e-9);
	}

	#[test]
	fn test_diff_first_read() {
		let spec = Spec::default();
		let mut st = State::default();
		st.water_gou = Some(1.5);
		let diff = snapshot_diff(&st, 1700.0, &spec);
		assert!(diff.initial);
		// stateは更新されない
		assert!(st.rice_g.is_none());
		assert!((st.water_gou.unwrap() - 1.5).abs() < 1e-9);
	}

	#[test]
	fn test_diff_consumption_fixed_1to1() {
		let spec = Spec::default();
		let mut st = State::default();
		st.rice_g = Some(2000.0);
		st.water_gou = Some(2.0);
		// 米が1合分 (実測154.4g) 減ったら水も1合減る (炊き方不問の固定レート)
		let diff = snapshot_diff(&st, 2000.0 - 154.4, &spec);
		assert!((diff.consumed_gou.unwrap() - 1.0).abs() < 1e-9);
		assert!((diff.water_delta_gou.unwrap() + 1.0).abs() < 1e-9);
		assert!((diff.water_gou_estimated.unwrap() - 1.0).abs() < 1e-9);
		// stateは更新されない (スナップショット更新は setremaining のみ)
		assert!((st.rice_g.unwrap() - 2000.0).abs() < 1e-9);
		assert!((st.water_gou.unwrap() - 2.0).abs() < 1e-9);
	}

	#[test]
	fn test_diff_refill_keeps_water() {
		let spec = Spec::default();
		let mut st = State::default();
		st.rice_g = Some(500.0);
		st.water_gou = Some(1.0);
		let diff = snapshot_diff(&st, 2000.0, &spec);
		assert!(diff.refilled);
		// stateは更新されない
		assert!((st.rice_g.unwrap() - 500.0).abs() < 1e-9);
		assert!((st.water_gou.unwrap() - 1.0).abs() < 1e-9);
	}
}
