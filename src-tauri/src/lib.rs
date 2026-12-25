use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, WindowEvent,
};
use tauri_plugin_deep_link::DeepLinkExt;

mod livekit_bridge;

static TRAY_READY: AtomicBool = AtomicBool::new(false);

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn is_allowed_deep_link_route(route: &str) -> bool {
    if route.is_empty()
        || route.len() > 256
        || !route.starts_with('/')
        || route.contains("..")
        || route.chars().any(|c| c.is_control() || c == '\\')
    {
        return false;
    }
    let path_only = route.split(['?', '#']).next().unwrap_or("");
    matches!(
        path_only,
        "/" | "/chats" | "/meetings" | "/calendar" | "/login" | "/join"
    ) || path_only.starts_with("/chats/")
        || path_only.starts_with("/meetings/")
        || path_only.starts_with("/join/")
}

fn navigate_route(app: &AppHandle, route: &str) {
    if !is_allowed_deep_link_route(route) {
        return;
    }
    show_main_window(app);
    if let Some(window) = app.get_webview_window("main") {
        if let Ok(json_route) = serde_json::to_string(route) {
            let script = format!(
                "if ((window.location.pathname + window.location.search) !== {json_route}) {{ window.history.pushState({{}}, '', {json_route}); window.dispatchEvent(new PopStateEvent('popstate')); }}"
            );
            let _ = window.eval(&script);
        }
    }
}

fn handle_deep_link_url(app: &AppHandle, raw_url: &str) {
    if let Some(rest) = raw_url.strip_prefix("odinmeet://") {
        let trimmed = rest.trim_matches('/');
        if !trimmed.is_empty() {
            let route = format!("/{trimmed}");
            if is_allowed_deep_link_route(&route) {
                navigate_route(app, &route);
                return;
            }
        }
    }
    show_main_window(app);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            for arg in args.iter().skip(1) {
                if arg.starts_with("odinmeet://") {
                    handle_deep_link_url(app, arg);
                    return;
                }
            }
            show_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_deep_link::init())
        .manage(livekit_bridge::LiveKitManager::default())
        .invoke_handler(tauri::generate_handler![
            livekit_bridge::lk_connect,
            livekit_bridge::lk_disconnect,
            livekit_bridge::lk_set_mic_enabled,
            livekit_bridge::lk_set_camera_enabled,
            livekit_bridge::lk_publish_data,
            livekit_bridge::lk_get_state,
        ])
        .setup(|app| {
            // Enable WebRTC, MediaStream, and camera/mic permissions in Linux WebKitGTK
            #[cfg(target_os = "linux")]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.with_webview(|webview| {
                    use webkit2gtk::{PermissionRequestExt, SettingsExt, WebViewExt};
                    let wk = webview.inner();
                    if let Some(settings) = wk.settings() {
                        settings.set_enable_media_stream(true);
                        settings.set_enable_webrtc(true);
                        settings.set_enable_mediasource(true);
                        settings.set_enable_encrypted_media(true);
                        settings.set_media_playback_requires_user_gesture(false);
                    }
                    wk.connect_permission_request(|wv, request| {
                        let uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
                        let trusted_origin = uri.starts_with("tauri://localhost")
                            || uri.starts_with("http://tauri.localhost")
                            || uri.starts_with("https://tauri.localhost");
                        let is_user_media = {
                            use webkit2gtk::glib::object::ObjectExt;
                            request.is::<webkit2gtk::UserMediaPermissionRequest>()
                        };
                        if trusted_origin && is_user_media {
                            request.allow();
                        } else {
                            request.deny();
                        }
                        true
                    });
                });
            }

            // Register deep link handler for incoming odinmeet:// URIs
            let handle = app.handle().clone();
            app.deep_link().on_open_url(move |event| {
                for url in event.urls() {
                    handle_deep_link_url(&handle, url.as_str());
                }
            });

            // Build native system tray menu (Open, Chats, Meetings, Calendar, Quit)
            let open_item = MenuItem::with_id(app, "open", "Open OdinMeet", true, None::<&str>)?;
            let chats_item = MenuItem::with_id(app, "chats", "Chats", true, None::<&str>)?;
            let meetings_item = MenuItem::with_id(app, "meetings", "Meetings", true, None::<&str>)?;
            let calendar_item = MenuItem::with_id(app, "calendar", "Calendar", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit OdinMeet", true, None::<&str>)?;

            let tray_menu = Menu::with_items(
                app,
                &[
                    &open_item,
                    &chats_item,
                    &meetings_item,
                    &calendar_item,
                    &sep,
                    &quit_item,
                ],
            )?;

            let mut tray_builder = TrayIconBuilder::with_id("odinmeet-tray")
                .menu(&tray_menu)
                .tooltip("OdinMeet")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main_window(app),
                    "chats" => navigate_route(app, "/chats"),
                    "meetings" => navigate_route(app, "/meetings"),
                    "calendar" => navigate_route(app, "/calendar"),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }

            if tray_builder.build(app).is_ok() {
                TRAY_READY.store(true, Ordering::Relaxed);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Keep OdinMeet alive in the system tray when closing the window if tray is available
            if let WindowEvent::CloseRequested { api, .. } = event {
                if TRAY_READY.load(Ordering::Relaxed) {
                    let _ = window.hide();
                    api.prevent_close();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running OdinMeet Desktop");
}
