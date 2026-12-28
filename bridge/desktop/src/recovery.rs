use super::webview_failure::{self, Failure, INTERVAL};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, SetWindowPlacement, SW_HIDE, WINDOWPLACEMENT};

#[derive(Clone, Copy)]
enum Cause {
    Process(Failure),
    ReloadFailed,
    Open,
}

#[derive(Debug, PartialEq)]
enum Action {
    Reload,
    Replace,
    Stop,
}

fn decide(history: &mut Vec<Instant>, now: Instant, cause: Cause) -> Action {
    if matches!(cause, Cause::Open) {
        return Action::Replace;
    }
    history.retain(|at| now.duration_since(*at) < INTERVAL);
    if history.len() >= 3 {
        return Action::Stop;
    }
    history.push(now);
    match cause {
        Cause::Process(Failure::Renderer) => Action::Reload,
        _ => Action::Replace,
    }
}

static HISTORY: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
static GENERATION: AtomicUsize = AtomicUsize::new(0);
// Only workers take this lock. The event loop must remain free to destroy and create windows.
static WINDOW: Mutex<()> = Mutex::new(());

pub fn watch(window: &WebviewWindow) {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let app = window.app_handle().clone();
    webview_failure::watch(window, |line| tracing::warn!("{line}"), move |failure, core| {
        if GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        let mut cause = Cause::Process(failure);
        if failure == Failure::Renderer {
            if next(cause) != Action::Reload {
                return;
            }
            let result = unsafe { core.Reload() };
            tracing::info!(?result, "WebView2 reload");
            if result.is_ok() {
                return;
            }
            cause = Cause::ReloadFailed;
        }
        schedule(&app, Some((generation, cause)));
    });
}

fn next(cause: Cause) -> Action {
    let action = decide(&mut HISTORY.lock().unwrap(), Instant::now(), cause);
    if action == Action::Stop {
        tracing::warn!("WebView2 recovery limit reached");
    }
    action
}

pub fn open(app: &AppHandle) {
    schedule(app, None);
}

fn schedule(app: &AppHandle, failed: Option<(usize, Cause)>) {
    let app = app.clone();
    thread::spawn(move || {
        let _guard = WINDOW.lock().unwrap();
        let old = app.get_webview_window("main");
        if let Some((generation, _)) = failed {
            if GENERATION.load(Ordering::SeqCst) != generation {
                return;
            }
        } else if let Some(window) = &old {
            super::present(&app);
            let (send, receive) = mpsc::channel();
            let probe = "Boolean(document.getElementById('root')?.firstElementChild)";
            let healthy = window.eval_with_callback(probe, move |answer| {
                let _ = send.send(answer);
            }).is_ok() && receive.recv_timeout(Duration::from_secs(4)).is_ok_and(|answer| answer == "true");
            if healthy {
                return;
            }
            tracing::warn!("WebView2 open check failed");
        }
        let cause = failed.map_or(Cause::Open, |(_, cause)| cause);
        if next(cause) == Action::Replace {
            let result = replace(&app, old);
            tracing::info!(?result, "WebView2 window replacement");
        }
    });
}

fn replace(app: &AppHandle, old: Option<WebviewWindow>) -> Result<(), Box<dyn std::error::Error>> {
    // WINDOWPLACEMENT retains the normal bounds even while minimised or maximised.
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let mut visible = true;
    let mut minimized = false;
    let mut positioned = false;
    if let Some(window) = old {
        visible = window.is_visible().unwrap_or(true);
        minimized = window.is_minimized().unwrap_or(false);
        if let Ok(hwnd) = window.hwnd() {
            positioned = unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_ok();
        }
        if !visible {
            placement.showCmd = SW_HIDE.0 as u32;
        }
        let (send, receive) = mpsc::channel();
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let _ = send.send(());
            }
        });
        window.destroy()?;
        // Tauri releases the main label on Destroyed, not when destroy() returns.
        receive.recv_timeout(Duration::from_secs(5))?;
    }
    let config = app.config().app.windows.iter().find(|c| c.label == "main")
        .ok_or("missing main window configuration")?;
    let window = WebviewWindowBuilder::from_config(app, config)?.build()?;
    watch(&window);
    super::PAGE_HIDDEN.store(false, Ordering::SeqCst);
    if positioned {
        unsafe { SetWindowPlacement(window.hwnd()?, &placement)? };
    } else if visible {
        window.show()?;
        if minimized {
            window.minimize()?;
        }
    }
    if !visible || minimized {
        super::show_page(&window.as_ref().window(), false);
    } else {
        super::present(app);
    }
    Ok(())
}

#[test]
fn recovery_decisions() {
    let mut history = Vec::new();
    let now = Instant::now();
    assert_eq!(decide(&mut history, now, Cause::Process(Failure::Renderer)), Action::Reload);
    assert_eq!(decide(&mut history, now, Cause::ReloadFailed), Action::Replace);
    assert_eq!(decide(&mut history, now, Cause::Process(Failure::Browser)), Action::Replace);
    assert_eq!(decide(&mut history, now, Cause::Process(Failure::Renderer)), Action::Stop);
    assert_eq!(decide(&mut history, now, Cause::Open), Action::Replace);
    assert_eq!(decide(&mut history, now + INTERVAL, Cause::Process(Failure::Renderer)), Action::Reload);
}
