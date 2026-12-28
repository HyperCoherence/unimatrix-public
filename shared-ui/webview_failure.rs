use webview2_com::{Microsoft::Web::WebView2::Win32::*, ProcessFailedEventHandler};
use windows::core::Interface;

#[derive(Clone, Copy, PartialEq)]
pub enum Failure {
    Renderer,
    Browser,
}

pub const INTERVAL: std::time::Duration = std::time::Duration::from_secs(600);

pub fn watch(
    window: &tauri::WebviewWindow,
    log: impl Fn(String) + Clone + Send + 'static,
    recover: impl Fn(Failure, &ICoreWebView2) + Send + 'static,
) {
    let registration_log = log.clone();
    let report = log.clone();
    let result = window.with_webview(move |view| unsafe {
        let handler = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
            let _ = args.ProcessFailedKind(&mut kind);
            let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON(-1);
            let mut code = None;
            if let Ok(details) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                let _ = details.Reason(&mut reason);
                let mut value = 0;
                code = details.ExitCode(&mut value).ok().map(|_| value);
            }
            report(format!("WebView2 ProcessFailed kind={} reason={} exit_code={code:?}", kind.0, reason.0));
            if let Some(core) = sender {
                match kind {
                    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => recover(Failure::Renderer, &core),
                    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => recover(Failure::Browser, &core),
                    _ => {}
                }
            }
            Ok(())
        }));
        let result = view.controller().CoreWebView2().and_then(|core| core.add_ProcessFailed(&handler, &mut 0));
        if let Err(error) = result {
            registration_log(format!("WebView2 ProcessFailed registration failed: {error}"));
        }
    });
    if let Err(error) = result {
        log(format!("WebView2 access failed: {error}"));
    }
}
