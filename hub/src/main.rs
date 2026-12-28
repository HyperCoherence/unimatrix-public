//! Starts the Task Hub.
//!
//! It is set up by environment variables. `--config <file>` names a file of
//! `NAME=value` lines that sets them too, and the environment wins over it.
//! Relative paths in the file are taken from its folder, which is where the
//! database goes unless `HUB_DB` says otherwise.
//!
//! - `HUB_DB`: the database (`hub.db`).
//! - `HUB_ADDR`: where to listen for plain HTTP, such as behind Caddy
//!   (`0.0.0.0:8787`, or nowhere once `HUB_DOMAIN` is set).
//! - `HUB_DOMAIN`: the domain name to serve HTTPS for, or several separated by
//!   commas. The hub gets the certificate from Let's Encrypt and renews it
//!   itself, answering the challenge on the HTTPS port, so that port has to be
//!   reachable from the internet.
//! - `HUB_HTTPS_ADDR`: where to listen for HTTPS (`0.0.0.0:443`).
//! - `HUB_ACME_EMAIL`: given to Let's Encrypt, which writes there about a
//!   certificate that is running out.
//! - `HUB_ACME_CACHE`: where the certificate is kept (`acme` beside the database).
//! - `HUB_ACME_STAGING`: `1` for test certificates from Let's Encrypt's staging
//!   service, which no device trusts but which has far higher limits.
//! - `HUB_ACME_DIRECTORY`: another ACME service to get the certificate from,
//!   such as a company's own, and `HUB_ACME_ROOT`, a PEM file of the only
//!   certificates to trust when talking to it.
//! - `HUB_RELAY_MB`: how much memory messages on their way may take up.
//! - `HUB_FCM_CREDENTIALS`: a Firebase service account file, for waking phones.
//! - `HUB_TRUSTED_PROXIES`: comma-separated proxy IPs or CIDRs whose
//!   `X-Forwarded-For` header is trusted (empty by default).
//!
//! On Windows, `unimatrix-hub service` runs it as the Windows service the
//! installer sets up (see `service.rs`).

#[cfg(windows)]
mod service;

use anyhow::Context;
use axum_server::accept::Accept;
use hyper_util::rt::TokioTimer;
use rustls_acme::{caches::DirCache, AcmeConfig};
use std::{
    collections::HashMap,
    future::Future,
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    pin::Pin,
    time::Duration,
};
use tokio_stream::StreamExt;
use unimatrix_hub::{router, Hub, TrustedProxies};

/// How many devices may be waiting to be let in at once. After a restart every
/// device comes back within a few seconds, and one that finds no room here is
/// turned away and has to try again.
const WAITING_AT_THE_DOOR: u32 = 8192;
const USAGE: &str = "usage: unimatrix-hub [service] [--config <file>]";

fn main() -> anyhow::Result<()> {
    let (mut service, mut config) = (false, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "service" => service = true,
            "--config" => config = Some(PathBuf::from(args.next().context(USAGE)?)),
            "--version" => {
                println!("unimatrix-hub {}", unimatrix_version::version());
                return Ok(());
            }
            _ => anyhow::bail!("{USAGE}"),
        }
    }
    if service {
        #[cfg(windows)]
        return service::run(config);
        #[cfg(not(windows))]
        anyhow::bail!("`service` is for Windows. Elsewhere, systemd runs the hub as it is.");
    }
    log_to(None)?;
    let settings = Settings::load(config.as_deref())?;
    tokio::runtime::Runtime::new()?.block_on(run(settings))
}

/// Logs to the terminal, or to a file when there is none, as for a service.
fn log_to(file: Option<&Path>) -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    let log = tracing_subscriber::fmt().with_env_filter(filter);
    match file {
        None => log.init(),
        Some(path) => {
            // Starts afresh past 10 MB, keeping the one before.
            if std::fs::metadata(path).is_ok_and(|file| file.len() > 10 * 1024 * 1024) {
                let _ = std::fs::rename(path, path.with_extension("log.old"));
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .with_context(|| format!("opening {}", path.display()))?;
            log.with_ansi(false).with_writer(std::sync::Mutex::new(file)).init();
        }
    }
    Ok(())
}

/// The hub's settings: the environment first, then the file named by `--config`.
pub(crate) struct Settings {
    file: HashMap<String, String>,
    dir: Option<PathBuf>,
}

impl Settings {
    pub(crate) fn load(config: Option<&Path>) -> anyhow::Result<Self> {
        let Some(config) = config else { return Ok(Self { file: HashMap::new(), dir: None }) };
        let text = std::fs::read_to_string(config).with_context(|| format!("reading {}", config.display()))?;
        let file = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.trim().to_string(), value.trim().trim_matches('"').to_string()))
            .collect();
        Ok(Self { file, dir: config.parent().map(Path::to_path_buf) })
    }

    /// A setting, unless it is missing or empty.
    fn get(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().or_else(|| self.file.get(name).cloned()).filter(|value| !value.is_empty())
    }

    /// A path, taken from the config file's folder when it is relative.
    fn path(&self, name: &str) -> Option<PathBuf> {
        let path = PathBuf::from(self.get(name)?);
        Some(match &self.dir {
            Some(dir) if path.is_relative() => dir.join(path),
            _ => path,
        })
    }
}

async fn listen(address: &str) -> anyhow::Result<tokio::net::TcpListener> {
    let address = tokio::net::lookup_host(address).await?.next().with_context(|| format!("{address} names no address"))?;
    let socket = match address {
        std::net::SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
        std::net::SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
    };
    // As `TcpListener::bind` does it: a restart can take the address over at once.
    #[cfg(not(windows))]
    socket.set_reuseaddr(true)?;
    socket.bind(address).with_context(|| format!("listening on {address}"))?;
    Ok(socket.listen(WAITING_AT_THE_DOOR)?)
}

/// Runs the Task Hub until it fails.
pub(crate) async fn run(settings: Settings) -> anyhow::Result<()> {
    tracing::info!("Task Hub {}", unimatrix_version::version());
    let db =settings.path("HUB_DB").unwrap_or_else(|| settings.dir.clone().unwrap_or_default().join("hub.db"));
    // Messages on their way wait in memory. This is how much of it they may take up.
    let room = settings
        .get("HUB_RELAY_MB")
        .and_then(|megabytes| megabytes.parse::<usize>().ok())
        .map_or(unimatrix_hub::RELAY_ROOM_BYTES, |megabytes| megabytes * 1024 * 1024);
    let mut hub = Hub::with_room(&db.to_string_lossy(), room)?;
    if let Some(proxies) = settings.get("HUB_TRUSTED_PROXIES") {
        let trusted = TrustedProxies::parse(&proxies).context("HUB_TRUSTED_PROXIES")?;
        hub = hub.with_trusted_proxies(trusted);
        tracing::info!("trusting forwarding headers from configured proxies");
    }
    // Phones are woken through Firebase when the operator has given it a service account.
    match settings.path("HUB_FCM_CREDENTIALS") {
        Some(file) => {
            let credentials = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
            hub = hub.with_push(unimatrix_hub::Push::fcm(&credentials).context("HUB_FCM_CREDENTIALS")?);
            tracing::info!("phones are woken through Firebase");
        }
        None => tracing::info!("no push service is set up, so phones are not woken (HUB_FCM_CREDENTIALS)"),
    }
    unimatrix_hub::keep_tidy(&hub);

    let domains: Vec<String> = settings
        .get("HUB_DOMAIN")
        .map(|names| names.split(',').map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).collect())
        .unwrap_or_default();
    let plain = settings.get("HUB_ADDR").or_else(|| domains.is_empty().then(|| "0.0.0.0:8787".to_string()));
    let serving_plain = {
        let hub = hub.clone();
        async move {
            let Some(address) = plain else { return std::future::pending().await };
            let listener = listen(&address).await?.into_std()?;
            tracing::info!("listening on http://{address}");
            let mut server = axum_server::from_tcp(listener)?;
            configure_http(&mut server);
            server
                .serve(router(hub).into_make_service_with_connect_info::<SocketAddr>())
                .await
                .context("serving HTTP")
        }
    };
    let serving_secure = async {
        if domains.is_empty() {
            return std::future::pending().await;
        }
        serve_https(&settings, &db, domains.clone(), hub.clone()).await
    };
    tokio::try_join!(serving_plain, serving_secure)?;
    Ok(())
}

/// Shared HTTP/1 and HTTP/2 connection timeouts for both plain HTTP and HTTPS listeners.
fn configure_http<Acc>(server: &mut axum_server::Server<SocketAddr, Acc>) {
    let builder = server.http_builder();
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(15));
    builder
        .http2()
        .timer(TokioTimer::new())
        .keep_alive_interval(Duration::from_secs(30))
        .keep_alive_timeout(Duration::from_secs(15));
}

/// Wraps a TLS acceptor with a handshake timeout so slow handshakes cannot tie up sockets.
#[derive(Clone)]
struct TimeoutAcceptor<A> {
    inner: A,
    timeout: Duration,
}

impl<A, I, S> Accept<I, S> for TimeoutAcceptor<A>
where
    A: Accept<I, S>,
    A::Future: Send + 'static,
    A::Stream: Send + 'static,
    A::Service: Send + 'static,
{
    type Stream = A::Stream;
    type Service = A::Service;
    type Future = Pin<Box<dyn Future<Output = io::Result<(Self::Stream, Self::Service)>> + Send>>;

    fn accept(&self, stream: I, service: S) -> Self::Future {
        let fut = self.inner.accept(stream, service);
        let timeout = self.timeout;
        Box::pin(async move {
            tokio::time::timeout(timeout, fut)
                .await
                .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "TLS handshake timed out")))
        })
    }
}

/// Serves HTTPS for the domains, with a certificate from Let's Encrypt that is
/// renewed before it runs out.
async fn serve_https(settings: &Settings, db: &Path, domains: Vec<String>, hub: Hub) -> anyhow::Result<()> {
    let address = settings.get("HUB_HTTPS_ADDR").unwrap_or_else(|| "0.0.0.0:443".to_string());
    let cache = settings.path("HUB_ACME_CACHE").unwrap_or_else(|| db.with_file_name("acme"));
    let staging = settings.get("HUB_ACME_STAGING").is_some_and(|value| value == "1");
    let mut acme = AcmeConfig::new(domains.clone());
    if let Some(root) = settings.path("HUB_ACME_ROOT") {
        acme = acme.client_tls_config(trusting(&root)?);
    }
    let acme = acme
        .contact(settings.get("HUB_ACME_EMAIL").map(|email| format!("mailto:{email}")))
        .cache(DirCache::new(cache));
    let mut certificates = match settings.get("HUB_ACME_DIRECTORY") {
        Some(directory) => acme.directory(directory),
        None => acme.directory_lets_encrypt(!staging),
    }
    .state();
    let acceptor = TimeoutAcceptor {
        inner: certificates.axum_acceptor(certificates.default_rustls_config()),
        timeout: Duration::from_secs(15),
    };
    tokio::spawn(async move {
        while let Some(event) = certificates.next().await {
            match event {
                Ok(done) => tracing::info!("certificate: {done:?}"),
                Err(error) => tracing::error!("certificate: {error:?}"),
            }
        }
    });
    let listener = listen(&address).await?.into_std()?;
    tracing::info!("listening on https://{} ({address}){}", domains.join(", https://"), if staging { " with a test certificate" } else { "" });
    let mut server = axum_server::from_tcp(listener)?.acceptor(acceptor);
    configure_http(&mut server);
    server
        .serve(router(hub).into_make_service_with_connect_info::<SocketAddr>())
        .await
        .context("serving HTTPS")
}

/// Talks to the ACME service trusting only the certificates in this file,
/// such as a company's own certificate authority.
fn trusting(root: &Path) -> anyhow::Result<std::sync::Arc<rustls_acme::rustls::ClientConfig>> {
    use rustls_acme::rustls::{
        crypto::ring::default_provider,
        pki_types::{pem::PemObject, CertificateDer},
        ClientConfig, RootCertStore,
    };
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(root).with_context(|| format!("reading {}", root.display()))? {
        roots.add(certificate.with_context(|| format!("reading {}", root.display()))?)?;
    }
    let config = ClientConfig::builder_with_provider(default_provider().into())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(std::sync::Arc::new(config))
}
