//! One-time sign-in window.
//!
//! Opens claude.ai's normal login page in a WebView2 window. The person signs in the way
//! they always do; the app never sees the password. Once claude.ai sets its `sessionKey`
//! cookie, the app reads it from the webview's cookie store and the window is closed.
//! Cookies are read asynchronously: the event loop never waits on WebView2.
//! The webview (and its ~50 MB of browser processes) only exists while this window is open.

use anyhow::{Context, Result};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tao::dpi::{LogicalSize, PhysicalSize};
use tao::event_loop::EventLoopWindowTarget;
use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows};
use tao::window::{Icon, Window, WindowBuilder, WindowId};
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_2, ICoreWebView2CookieList};
use webview2_com::{GetCookiesCompletedHandler, take_pwstr};
use windows_core::{HSTRING, Interface, PCWSTR, PWSTR};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

/// Identity providers claude.ai offers on its login page.
const SIGN_IN_HOSTS: &[&str] = &["accounts.google.com", "appleid.apple.com"];

/// The app icon's resource ID in the exe, set by `build.rs`.
const APP_ICON: u16 = 1;

/// Whether a popup URL is a sign-in page we should let open.
fn is_sign_in_popup(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    SIGN_IN_HOSTS.contains(&host)
}

const LOGIN_URL: &str = "https://claude.ai/login";
const COOKIE_URL: &str = "https://claude.ai";
const SESSION_COOKIE: &str = "sessionKey";
/// Ask again if WebView2 hasn't answered a cookie request in this long.
const COOKIE_RETRY: Duration = Duration::from_secs(10);

/// wry's default WebView2 flags, plus `UserAgentClientHint` so the webview stops sending
/// `Sec-CH-UA: "Microsoft Edge WebView2"`. Google's sign-in refuses embedded browsers, and
/// that header (or a user agent that disagrees with it) is how it spots them.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,UserAgentClientHint";

/// A desktop Edge user agent for the installed WebView2 version, e.g. `Edg/157.0.0.0`.
/// It has to match the real engine: a stale hard-coded version is itself a red flag.
fn edge_user_agent() -> Option<String> {
    let version = wry::webview_version().ok()?;
    let major = version.split('.').next().filter(|m| m.parse::<u32>().is_ok())?;
    Some(edge_user_agent_for(major))
}

fn edge_user_agent_for(major: &str) -> String {
    format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/{major}.0.0.0 Safari/537.36 Edg/{major}.0.0.0"
    )
}

pub struct LoginWindow {
    // Field order is drop order: the webview must go before its window.
    webview: WebView,
    _context: WebContext,
    window: Window,
    /// A session already known to be expired; ignore it if the profile still holds it.
    reject: Option<String>,
    cookies: Rc<CookieCheck>,
}

/// State shared with WebView2's cookie callback, which runs later on this same thread.
#[derive(Default)]
struct CookieCheck {
    /// When the request in flight was made; `None` when none is.
    asked_at: Cell<Option<Instant>>,
    found: RefCell<Option<String>>,
}

impl LoginWindow {
    pub fn open<T: 'static>(target: &EventLoopWindowTarget<T>, profile: &Path, reject: Option<String>) -> Result<Self> {
        // Windows wants two sizes: 16 px (scaled) for the title bar, and its default for the taskbar.
        let title_bar = LogicalSize::new(16, 16).to_physical(target.primary_monitor().map_or(1.0, |m| m.scale_factor()));
        let icon = |size: Option<PhysicalSize<u32>>| Icon::from_resource(APP_ICON, size).ok();
        let window = WindowBuilder::new()
            .with_title("Sign in to Claude · claude-meter")
            .with_window_icon(icon(Some(title_bar)))
            .with_taskbar_icon(icon(None))
            .with_inner_size(LogicalSize::new(480.0, 720.0))
            .build(target)
            .context("creating the sign-in window")?;
        // Own browser profile, so the person's other browsers are untouched and the
        // sign-in survives restarts (re-login is usually one click).
        let mut context = WebContext::new(Some(profile.to_path_buf()));
        let mut builder =
            WebViewBuilder::new_with_web_context(&mut context)
                .with_url(LOGIN_URL)
                .with_additional_browser_args(BROWSER_ARGS)
                // "Continue with Google/Apple" open a popup and hand the result back through
                // `window.opener`. Without a handler wry blocks every popup, and claude.ai then
                // says "There was an error logging you in". Let WebView2 open sign-in popups
                // itself, which keeps the opener link; anything else stays blocked.
                .with_new_window_req_handler(|url, _| {
                    if is_sign_in_popup(&url) { NewWindowResponse::Allow } else { NewWindowResponse::Deny }
                });
        // Present as regular desktop Edge (WebView2 is the same engine). If the version
        // can't be read, keep WebView2's own user agent rather than guess one.
        if let Some(ua) = edge_user_agent() {
            builder = builder.with_user_agent(&ua);
        }
        let webview = builder.build(&window).context("starting WebView2 (is the WebView2 runtime installed?)")?;
        Ok(Self { webview, _context: context, window, reject, cookies: Rc::default() })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    /// The session cookie once claude.ai has set it, else `None`. Never blocks: each call
    /// returns what the last cookie request found and, if none is in flight, starts one.
    ///
    /// wry's `cookies_for_url` waits for WebView2 in a nested message loop. While the
    /// Google sign-in popup was open that wait could last forever, freezing the tray menu.
    pub fn session_key(&self) -> Option<String> {
        if let Some(key) = self.cookies.found.borrow().clone() {
            return Some(key);
        }
        let now = Instant::now();
        if self.cookies.asked_at.get().is_some_and(|t| now.duration_since(t) < COOKIE_RETRY) {
            return None;
        }
        self.cookies.asked_at.set(Some(now));
        if let Err(e) = self.request_cookies() {
            self.cookies.asked_at.set(None);
            eprintln!("warning: reading the sign-in cookie: {e}");
        }
        None
    }

    fn request_cookies(&self) -> windows_core::Result<()> {
        let check = Rc::clone(&self.cookies);
        let reject = self.reject.clone();
        let handler = GetCookiesCompletedHandler::create(Box::new(move |result, list| {
            check.asked_at.set(None);
            result?;
            let key = match list {
                Some(list) => find_cookie(&list, SESSION_COOKIE)?,
                None => None,
            };
            if let Some(key) = key.filter(|k| !k.is_empty() && reject.as_deref() != Some(k.as_str())) {
                *check.found.borrow_mut() = Some(key);
            }
            Ok(())
        }));
        let uri = HSTRING::from(COOKIE_URL);
        let webview = self.webview.webview().cast::<ICoreWebView2_2>()?;
        // SAFETY: COM calls on the thread that created the webview; `uri` outlives the
        // call, and WebView2 holds its own reference to `handler`.
        unsafe { webview.CookieManager()?.GetCookies(PCWSTR::from_raw(uri.as_ptr()), &handler) }
    }
}

/// The value of the cookie called `name`, if the list has one.
fn find_cookie(list: &ICoreWebView2CookieList, name: &str) -> windows_core::Result<Option<String>> {
    // SAFETY: plain COM getters; `take_pwstr` frees each string WebView2 allocates.
    unsafe {
        let mut count = 0;
        list.Count(&mut count)?;
        for i in 0..count {
            let cookie = list.GetValueAtIndex(i)?;
            let mut cookie_name = PWSTR::null();
            cookie.Name(&mut cookie_name)?;
            if take_pwstr(cookie_name) == name {
                let mut value = PWSTR::null();
                cookie.Value(&mut value)?;
                return Ok(Some(take_pwstr(value)));
            }
        }
    }
    Ok(None)
}

/// How often, and how far apart, to try deleting the profile. WebView2's browser
/// processes can keep files open for a moment after the window closes.
const CLEAR_ATTEMPTS: u32 = 5;
const CLEAR_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

/// Sign-out: forget the login window's browser profile too (its Google/Apple and
/// claude.ai cookies). Retries briefly; the error names the folder left behind.
pub fn clear_profile(profile: &Path) -> Result<()> {
    remove_dir_with_retry(profile, CLEAR_ATTEMPTS, CLEAR_RETRY_DELAY)
}

fn remove_dir_with_retry(dir: &Path, attempts: u32, delay: std::time::Duration) -> Result<()> {
    let mut last = None;
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(delay);
        }
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    let err = last.map_or_else(|| anyhow::anyhow!("no attempts made"), anyhow::Error::from);
    Err(err.context(format!("could not delete the sign-in profile at {}; delete it by hand", dir.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_uses_the_engine_version() {
        let ua = edge_user_agent_for("157");
        assert!(ua.contains("Chrome/157.0.0.0 Safari/537.36 Edg/157.0.0.0"));
        assert!(!ua.contains("  "));
    }

    #[test]
    fn only_sign_in_popups_are_allowed() {
        assert!(is_sign_in_popup("https://accounts.google.com/o/oauth2/v2/auth?client_id=x"));
        assert!(is_sign_in_popup("https://appleid.apple.com/auth/authorize"));
        assert!(!is_sign_in_popup("http://accounts.google.com/"));
        assert!(!is_sign_in_popup("https://accounts.google.com.evil.example/"));
        assert!(!is_sign_in_popup("https://www.anthropic.com/legal/privacy"));
    }

    #[test]
    fn removing_a_profile_deletes_it_and_tolerates_a_missing_one() {
        let dir = std::env::temp_dir().join(format!("claude-meter-test-profile-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Default")).unwrap();
        std::fs::write(dir.join("Default").join("Cookies"), b"x").unwrap();
        let no_delay = std::time::Duration::ZERO;
        remove_dir_with_retry(&dir, 3, no_delay).unwrap();
        assert!(!dir.exists());
        remove_dir_with_retry(&dir, 3, no_delay).unwrap();
    }

    #[test]
    fn a_profile_that_cannot_be_removed_is_reported() {
        let file = std::env::temp_dir().join(format!("claude-meter-test-file-{}", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let err = remove_dir_with_retry(&file, 2, std::time::Duration::ZERO).unwrap_err();
        std::fs::remove_file(&file).unwrap();
        assert!(format!("{err:#}").contains(&file.display().to_string()));
    }
}
