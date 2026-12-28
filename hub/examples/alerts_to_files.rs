//! A Task Hub that writes each alert to a file instead of handing it to Firebase,
//! for trying alerts without a Firebase project.
//!
//! cargo run -p unimatrix-hub --example alerts_to_files -- <database> <address> <alerts folder>
//!
//! Each alert lands in the folder as base64, still sealed for its App. A debug
//! build of the Android App takes it as if it had been pushed:
//! adb shell am broadcast -n com.octagoninteractive.unimatrix.app/.DebugAlertReceiver --es sealed64 <file contents>

use axum::{routing::post, Json, Router};
use data_encoding::BASE64;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(database), Some(address), Some(folder)) = (args.next(), args.next(), args.next()) else {
        anyhow::bail!("usage: alerts_to_files <database> <address> <alerts folder>");
    };
    std::fs::create_dir_all(&folder)?;

    // A stand-in for Google's token service and Firebase, on a port of its own.
    let count = Arc::new(AtomicUsize::new(0));
    let (written, into) = (count.clone(), folder.clone());
    let firebase = Router::new()
        .route("/token", post(|| async { Json(serde_json::json!({ "access_token": "local", "expires_in": 3600 })) }))
        .route(
            "/send",
            post(move |Json(body): Json<serde_json::Value>| {
                let number = written.fetch_add(1, Ordering::SeqCst) + 1;
                let sealed = body["message"]["data"]["sealed"].as_str().unwrap_or_default().to_string();
                let file = std::path::Path::new(&into).join(format!("alert-{number}.b64"));
                if let Err(error) = std::fs::write(&file, BASE64.encode(sealed.as_bytes())) {
                    eprintln!("could not write {}: {error}", file.display());
                } else {
                    println!("alert for {} written to {}", body["message"]["token"], file.display());
                }
                async { "{}" }
            }),
        );
    let stand_in = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://127.0.0.1:{}", stand_in.local_addr()?.port());
    tokio::spawn(async move { axum::serve(stand_in, firebase).await });

    // The Task Hub's test key, which signs nothing real and is only shown to the stand-in.
    let credentials = serde_json::json!({
        "project_id": "local", "client_email": "local@example.invalid",
        "private_key": include_str!("../src/test_key.pem"), "token_uri": format!("{base}/token"),
    });
    let push = unimatrix_hub::Push::fcm(&credentials.to_string())?.sending_to(&format!("{base}/send"));
    let hub = unimatrix_hub::Hub::open(&database)?.with_push(push);
    let listener = tokio::net::TcpListener::bind(&address).await?;
    println!("Task Hub on {address}, alerts to {folder}");
    unimatrix_hub::serve(listener, hub).await?;
    Ok(())
}
