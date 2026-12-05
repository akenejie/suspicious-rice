//! Windows: tao + wry (WebView2 / Edge Chromium) によるログインウィンドウ。
//!
//! WebView2ランタイムは Windows 10/11 には通常同梱されている。
//! リダイレクトは `navigation_handler` で検知する。
//!
//! 注意: tao のイベントループは返らない (`-> !`) ため、リダイレクト検知後は
//! このモジュール内で finish_login を実行して `std::process::exit` する。

use anyhow::{bail, Context, Result};
use std::path::Path;
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

use crate::{finish_login, CALLBACK_PREFIX};

#[derive(Clone, Debug)]
enum LoginEvent {
	Redirect(String),
	Loaded,
}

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
	let event_loop = EventLoopBuilder::<LoginEvent>::with_user_event().build();
	let window = WindowBuilder::new()
		.with_title("KitchenPocket ログイン")
		.with_inner_size(tao::dpi::LogicalSize::new(430.0, 780.0))
		.build(&event_loop)
		.context("ウィンドウを作成できませんでした")?;
	let proxy = event_loop.create_proxy();
	let prefix = CALLBACK_PREFIX.to_string();

	let webview = WebViewBuilder::new()
		.with_user_agent(crate::api::LOGIN_USER_AGENT)
		.with_url(url)
		.with_navigation_handler({
			let proxy = proxy.clone();
			move |uri| {
				// カスタムスキームへの遷移を検知したらナビゲーションを止めてURLを捕获する
				if uri.starts_with(&prefix) {
					let _ = proxy.send_event(LoginEvent::Redirect(uri));
					return false;
				}
				true
			}
		})
		.with_on_page_load_handler({
			let proxy = proxy.clone();
			move |event, _uri| {
				let tag = if matches!(event, wry::PageLoadEvent::Started) { "started" } else { "finished" };
				eprintln!("[page] {tag}");
				if matches!(event, wry::PageLoadEvent::Finished) {
					let _ = proxy.send_event(LoginEvent::Loaded);
					// Reactは非同期でフォームを描画するので遅延再診断も行う
					let p2 = proxy.clone();
					std::thread::spawn(move || {
						std::thread::sleep(std::time::Duration::from_millis(4000));
						let _ = p2.send_event(LoginEvent::Loaded);
					});
				}
			}
		})
		.build(&window)
		.context("WebView2 の初期化に失敗しました (Windows 10以降 + WebView2 Runtime が必要です)")?;

	let out_path = out_path.to_path_buf();
	let domain = domain.to_string();
	let verifier = verifier.to_string();
	let base_url = base_url.to_string();
	let api_key = api_key.to_string();

	println!("KitchenPocket ログインウィンドウを開きます。メールアドレスとパスワードでログインし、");
	println!("「キッチンポケットへのアクセスを許可する」を押してください (リダイレクトは自動で検知します)。");
	println!();
	println!("(表示されない場合用のURL: {url})");
	println!();

	event_loop.run(move |event, _, control_flow| {
		*control_flow = ControlFlow::Wait;
		match event {
			tao::event::Event::UserEvent(LoginEvent::Redirect(uri)) => {
				window.set_visible(false);
				let code = match finish_login(
					&domain,
					&uri,
					&verifier,
					&out_path,
					&base_url,
					&api_key,
					device_sel.clone(),
				) {
					Ok(()) => 0,
					Err(e) => {
						eprintln!("ERROR: {e:#}");
						1
					}
				};
				std::process::exit(code);
			}
			tao::event::Event::UserEvent(LoginEvent::Loaded) => {
				let _ = webview.evaluate_script_with_callback(
					"JSON.stringify({readyState: document.readyState, textLen: document.body ? document.body.innerText.length : -1, forms: document.forms.length, inputs: document.querySelectorAll('input').length})",
					|res| eprintln!("[diag] {res}"),
				);
			}
			tao::event::Event::WindowEvent {
				event: tao::event::WindowEvent::CloseRequested,
				..
			} => {
				eprintln!("ERROR: ログインを完了しませんでした (ウィンドウが閉じられました)");
				std::process::exit(1);
			}
			_ => {}
		}
	});
}
