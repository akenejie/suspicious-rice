//! プラットフォーム別のログインウィンドウ実装へのディスパッチ
//!
//! - Linux: gtk + webkit2gtk (システムのWebview、`platform_linux.rs`)
//! - Windows: tao + wry (WebView2 / Edge Chromium、`platform_windows.rs`)
//! - その他: `--manual` (URL貼り付け方式) のみ利用可

#[cfg(target_os = "linux")]
#[path = "platform_linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::run_login_window;

#[cfg(windows)]
#[path = "platform_windows.rs"]
mod windows;
#[cfg(windows)]
pub use windows::run_login_window;

#[cfg(not(any(target_os = "linux", windows)))]
pub fn run_login_window(
	_url: &str,
	_domain: &str,
	_verifier: &str,
	_out_path: &std::path::Path,
	_base_url: &str,
	_api_key: &str,
	_device_sel: Option<String>,
) -> anyhow::Result<()> {
	bail!("このプラットフォームでは webview を利用できません。--manual を使用してください");
}
