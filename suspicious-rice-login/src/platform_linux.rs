//! Linux: gtk + webkit2gtk (システムのWebview) によるログインウィンドウ。
//!
//! DMA-BUFレンダラの白画面バグ回避のため `WEBKIT_DISABLE_DMABUF_RENDERER=1` を
//! 自動設定する。リダイレクトは `connect_decide_policy` で検知する。

use anyhow::{bail, Context, Result};
use gtk::prelude::*;
use javascriptcore::ValueExt;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use webkit2gtk::{
	SettingsExt,
	LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt, PolicyDecisionExt,
	PolicyDecisionType, URIRequestExt, WebView, WebViewExt,
};

use crate::{finish_login, CALLBACK_PREFIX};

/// ログインウィンドウを開き、リダイレクトを検知してトークン発行〜json書き出しまで行う
pub fn run_login_window(
	url: &str,
	domain: &str,
	verifier: &str,
	out_path: &Path,
	base_url: &str,
	api_key: &str,
	device_sel: Option<String>,
) -> Result<()> {
	if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
		bail!("X11/Wayland セッションから実行してください (DISPLAY / WAYLAND_DISPLAY が未設定です)。--manual なら画面不要です");
	}

	// webkit2gtk 2.46+ のDMA-BUFレンダラ白画面バグの回避 (ユーザー設定済みなら尊重)
	if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
		std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
	}

	gtk::init().context("GTKを初期化できませんでした")?;

	let window = gtk::Window::new(gtk::WindowType::Toplevel);
	window.set_title("KitchenPocket ログイン");
	window.set_default_size(430, 780);

	let webview = WebView::new();
	// アプリ (Custom Tab = Android Chrome) と同じUser-Agentに統一
	if let Some(settings) = WebViewExt::settings(&webview) {
		settings.set_user_agent(Some(crate::api::LOGIN_USER_AGENT));
	}

	// カスタムスキームへの遷移を検知したらナビゲーションを止めてURLを捕获する
	let captured: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
	{
		let cap = captured.clone();
		webview.connect_decide_policy(move |_, decision, decision_type| {
			if decision_type == PolicyDecisionType::NavigationAction {
				let nav = decision.dynamic_cast_ref::<NavigationPolicyDecision>();
				if let Some(req) = nav.and_then(|n| n.navigation_action()).and_then(|a| a.request()) {
					if let Some(uri) = req.uri() {
						let uri = uri.to_string();
						if uri.starts_with(CALLBACK_PREFIX) {
							*cap.borrow_mut() = Some(uri);
							decision.ignore();
							gtk::main_quit();
							return true;
						}
					}
				}
			}
			false
		});
	}

	// ページロードログ + 遅延診断 (Reactが非同期でフォームを描画するため)
	{
		let wv = webview.clone();
		webview.connect_load_changed(move |_, event| {
			eprintln!("[page] {event:?}");
			if event == LoadEvent::Finished {
				let wv = wv.clone();
				glib::timeout_add_seconds_local(4, move || {
					let _ = wv.run_javascript(
						"JSON.stringify({readyState: document.readyState, textLen: document.body ? document.body.innerText.length : -1, forms: document.forms.length, inputs: document.querySelectorAll('input').length})",
						None::<&gtk::gio::Cancellable>,
						|res| match res {
							Ok(r) => {
								if let Some(v) = r.js_value() {
									let s = v.to_string_as_bytes().and_then(|b| String::from_utf8(b.to_vec()).ok());
									eprintln!("[diag] {}", s.unwrap_or_default());
								}
							}
							Err(e) => eprintln!("[diag] error: {e}"),
						},
					);
					glib::ControlFlow::Break
				});
			}
		});
	}

	window.connect_destroy(|_| gtk::main_quit());
	window.add(&webview);
	window.show_all();
	webview.load_uri(url);

	println!("KitchenPocket ログインウィンドウを開きます。メールアドレスとパスワードでログインし、");
	println!("「キッチンポケットへのアクセスを許可する」を押してください (リダイレクトは自動で検知します)。");
	println!();
	println!("(表示されない場合用のURL: {url})");
	println!();

	gtk::main();

	let result = captured.borrow().clone();
	match result {
		Some(uri) => finish_login(domain, &uri, verifier, out_path, base_url, api_key, device_sel),
		None => bail!("ログインを完了しませんでした (ウィンドウが閉じられました)"),
	}
}
