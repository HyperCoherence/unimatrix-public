//! Waking a phone when a Card needs its user.
//!
//! A machine marks a sealed message as an alert. The Task Hub hands it to the
//! phone vendor's push service as it arrived, sealed for the App, so neither
//! the Task Hub nor the push service can read it. The phone opens it itself.
//!
//! Android phones are reached through Firebase Cloud Messaging. The Task Hub's
//! operator sets it up with a Firebase service account (`HUB_FCM_CREDENTIALS`).

use super::*;
use data_encoding::{BASE64, BASE64URL_NOPAD};
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};

/// Firebase takes 4 KB of data in one message.
const MAX_PUSHED_BYTES: usize = 3_800;
/// An alert still helps a day later, when a phone that was off comes back.
const PUSH_LIFETIME: &str = "86400s";
/// How many alerts one App may be sent in `ALERT_WINDOW_SECONDS`.
const MAX_ALERTS: u32 = 30;
pub(crate) const ALERT_WINDOW_SECONDS: i64 = 10 * 60;
/// Maximum number of concurrent outbound push requests.
pub(crate) const MAX_CONCURRENT_PUSHES: usize = 32;
const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";

pub struct Push {
    client: reqwest::Client,
    fcm: Option<Fcm>,
    in_flight: Arc<tokio::sync::Semaphore>,
}

struct Fcm {
    client_email: String,
    key: RsaKeyPair,
    token_uri: String,
    send_url: String,
    /// The access token Google issued, and when it runs out.
    access: tokio::sync::Mutex<Option<(String, i64)>>,
}

/// Why a phone was not reached.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Missed {
    /// The phone's push token is no longer valid, so it is forgotten.
    Gone,
    Failed(String),
}

impl Push {
    /// A Task Hub that cannot wake phones. Alerts are then dropped.
    pub fn none() -> Self {
        Self {
            client: reqwest::Client::new(),
            fcm: None,
            in_flight: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_PUSHES)),
        }
    }

    /// Wakes Android phones through Firebase, as the service account in
    /// `credentials` (the JSON file Firebase hands out).
    pub fn fcm(credentials: &str) -> anyhow::Result<Self> {
        let account: serde_json::Value = serde_json::from_str(credentials)?;
        let field = |name: &str| {
            account[name].as_str().map(str::to_string).ok_or_else(|| anyhow::anyhow!("the service account has no {name}"))
        };
        let pem = field("private_key")?;
        let der: String = pem.lines().filter(|line| !line.starts_with("-----")).map(str::trim).collect();
        let der = BASE64.decode(der.as_bytes()).map_err(|_| anyhow::anyhow!("the service account's key cannot be read"))?;
        let key = RsaKeyPair::from_pkcs8(&der).map_err(|error| anyhow::anyhow!("the service account's key is not usable: {error}"))?;
        let project = field("project_id")?;
        Ok(Self {
            client: reqwest::Client::builder().timeout(Duration::from_secs(20)).build()?,
            fcm: Some(Fcm {
                client_email: field("client_email")?,
                key,
                token_uri: field("token_uri").unwrap_or_else(|_| "https://oauth2.googleapis.com/token".to_string()),
                send_url: format!("https://fcm.googleapis.com/v1/projects/{project}/messages:send"),
                access: tokio::sync::Mutex::default(),
            }),
            in_flight: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_PUSHES)),
        })
    }

    /// Sends to another Firebase address, for tests.
    pub fn sending_to(mut self, send_url: &str) -> Self {
        if let Some(fcm) = self.fcm.as_mut() {
            fcm.send_url = send_url.to_string();
        }
        self
    }

    /// The kinds of push token this Task Hub can deliver to.
    pub(crate) fn delivers(&self, kind: &str) -> bool {
        kind == "fcm" && self.fcm.is_some()
    }

    pub(crate) async fn send(&self, kind: &str, token: &str, message: &Sealed) -> Result<(), Missed> {
        let fcm = match (kind, &self.fcm) {
            ("fcm", Some(fcm)) => fcm,
            _ => return Err(Missed::Failed(format!("this Task Hub cannot deliver to {kind}"))),
        };
        let sealed = serde_json::to_string(&Sealed { alert: false, ..message.clone() }).expect("a message serialises");
        if sealed.len() > MAX_PUSHED_BYTES {
            return Err(Missed::Failed("the alert is too large for a push message".to_string()));
        }
        // High priority, so a sleeping phone shows it now rather than in its next maintenance window.
        let body = serde_json::json!({ "message": {
            "token": token,
            "data": { "sealed": sealed },
            "android": { "priority": "HIGH", "ttl": PUSH_LIFETIME },
        }});
        for attempt in 0..2 {
            let access = self.access_token(fcm, attempt > 0).await?;
            let response = self
                .client
                .post(&fcm.send_url)
                .bearer_auth(access)
                .json(&body)
                .send()
                .await
                .map_err(|error| Missed::Failed(format!("Firebase cannot be reached: {error}")))?;
            let status = response.status();
            if status.is_success() {
                return Ok(());
            }
            let text = response.text().await.unwrap_or_default();
            match status.as_u16() {
                // The access token ran out early. One more try with a new one.
                401 if attempt == 0 => continue,
                404 => return Err(Missed::Gone),
                400 if text.contains("registration token") || text.contains("UNREGISTERED") => return Err(Missed::Gone),
                _ => return Err(Missed::Failed(format!("Firebase answered {status}: {}", cut(&text, 300)))),
            }
        }
        Err(Missed::Failed("Firebase did not accept the Task Hub's sign-in".to_string()))
    }

    /// An access token for Firebase, asked of Google with a signed assertion and
    /// kept until shortly before it runs out.
    async fn access_token(&self, fcm: &Fcm, renew: bool) -> Result<String, Missed> {
        let mut access = fcm.access.lock().await;
        if let Some((token, until)) = access.as_ref() {
            if !renew && *until > now() + 60 {
                return Ok(token.clone());
            }
        }
        let assertion = fcm.assertion(now()).map_err(Missed::Failed)?;
        let response = self
            .client
            .post(&fcm.token_uri)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}"))
            .send()
            .await
            .map_err(|error| Missed::Failed(format!("Google cannot be reached: {error}")))?;
        if !response.status().is_success() {
            return Err(Missed::Failed(format!("Google refused the service account ({})", response.status())));
        }
        let granted: serde_json::Value =
            response.json().await.map_err(|_| Missed::Failed("Google sent an unreadable token".to_string()))?;
        let token = granted["access_token"].as_str().ok_or_else(|| Missed::Failed("Google sent no token".to_string()))?;
        let until = now() + granted["expires_in"].as_i64().unwrap_or(3600);
        *access = Some((token.to_string(), until));
        Ok(token.to_string())
    }
}

impl Fcm {
    /// A JSON Web Token, signed with the service account's key, that Google
    /// exchanges for an access token.
    fn assertion(&self, at: i64) -> Result<String, String> {
        let header = BASE64URL_NOPAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = serde_json::json!({
            "iss": self.client_email, "scope": FCM_SCOPE, "aud": self.token_uri, "iat": at, "exp": at + 3600,
        });
        let signed = format!("{header}.{}", BASE64URL_NOPAD.encode(claims.to_string().as_bytes()));
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(&RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), signed.as_bytes(), &mut signature)
            .map_err(|_| "the service account's key could not sign".to_string())?;
        Ok(format!("{signed}.{}", BASE64URL_NOPAD.encode(&signature)))
    }
}

impl Hub {
    /// Hands an alert to the phone of the App it is for. Nothing is kept: an
    /// alert that reaches no phone is of no use later.
    pub(crate) fn wake(&self, app: &str, message: Sealed) {
        let target: Option<(String, String)> = {
            let db = self.db.lock().expect("database lock");
            row(&db, "SELECT kind, token FROM push_tokens WHERE app_id = ?1", [app], |row| Ok((row.get(0)?, row.get(1)?)))
                .ok()
                .flatten()
        };
        let Some((kind, token)) = target else { return };
        if !self.push.delivers(&kind) || !self.alert_allowed(app) {
            return;
        }
        let Ok(permit) = self.push.in_flight.clone().try_acquire_owned() else {
            return;
        };
        let (hub, app) = (self.clone(), app.to_string());
        tokio::spawn(async move {
            let _permit = permit;
            match hub.push.send(&kind, &token, &message).await {
                Ok(()) => {}
                Err(Missed::Gone) => {
                    let db = hub.db.lock().expect("database lock");
                    if let Err(error) = db.execute("DELETE FROM push_tokens WHERE app_id = ?1 AND token = ?2", params![app, token]) {
                        tracing::error!("could not forget a push token: {error}");
                    }
                }
                Err(Missed::Failed(reason)) => tracing::warn!("could not wake a phone: {reason}"),
            }
        });
    }

    /// A machine gone wrong must not flood a phone, or use up the operator's push quota.
    fn alert_allowed(&self, app: &str) -> bool {
        let mut sent = self.alerts_sent.lock().expect("alerts lock");
        sent.retain(|_, (_, since)| now() - *since < ALERT_WINDOW_SECONDS);
        let (count, _) = sent.entry(app.to_string()).or_insert((0, now()));
        *count += 1;
        *count <= MAX_ALERTS
    }
}

#[derive(Deserialize)]
pub(crate) struct PushRegistration {
    /// The App, as it names itself. It can only be the App calling.
    #[serde(default)]
    pub(crate) app_id: Option<Uuid>,
    pub(crate) kind: String,
    pub(crate) token: String,
}

/// Keeps the push token of the calling App's phone, so alerts for that App reach it.
pub(crate) async fn register_push(
    State(hub): State<Hub>,
    headers: HeaderMap,
    Json(request): Json<PushRegistration>,
) -> ApiResult<Json<serde_json::Value>> {
    let token = request.token.trim();
    if token.is_empty() || token.len() > 4096 || !matches!(request.kind.as_str(), "fcm" | "apns") {
        return fail(StatusCode::BAD_REQUEST, "that is not a push token");
    }
    let db = hub.db.lock().expect("database lock");
    let app = app_caller(&db, &headers)?;
    if request.app_id.is_some_and(|named| named.to_string() != app) {
        return fail(StatusCode::FORBIDDEN, "an App keeps only its own push token");
    }
    db.execute(
        "INSERT INTO push_tokens (app_id, kind, token, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(app_id) DO UPDATE SET kind = excluded.kind, token = excluded.token, updated_at = excluded.updated_at",
        params![app, request.kind, token, now()],
    )?;
    // The App is told whether this Task Hub can wake it, though nothing depends on it.
    Ok(Json(serde_json::json!({ "delivers": hub.push.delivers(&request.kind) })))
}

/// Forgets the calling App's push token, as when it leaves this Task Hub.
pub(crate) async fn forget_push(State(hub): State<Hub>, headers: HeaderMap) -> ApiResult<Json<serde_json::Value>> {
    let db = hub.db.lock().expect("database lock");
    let app = app_caller(&db, &headers)?;
    db.execute("DELETE FROM push_tokens WHERE app_id = ?1", [app])?;
    Ok(Json(serde_json::json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{UnparsedPublicKey, RSA_PKCS1_2048_8192_SHA256};

    /// A key made for these tests. It signs nothing real.
    const TEST_KEY: &str = include_str!("test_key.pem");

    fn credentials(token_uri: &str) -> String {
        serde_json::json!({
            "type": "service_account", "project_id": "unimatrix-test", "client_email": "hub@unimatrix-test.iam.gserviceaccount.com",
            "private_key": TEST_KEY, "token_uri": token_uri,
        })
        .to_string()
    }

    #[test]
    fn the_assertion_is_signed_by_the_service_account() {
        let push = Push::fcm(&credentials("https://oauth2.example/token")).unwrap();
        let fcm = push.fcm.as_ref().unwrap();
        let assertion = fcm.assertion(1_000).unwrap();
        let parts: Vec<&str> = assertion.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims: serde_json::Value = serde_json::from_slice(&BASE64URL_NOPAD.decode(parts[1].as_bytes()).unwrap()).unwrap();
        assert_eq!((claims["iss"].as_str(), claims["scope"].as_str()), (Some("hub@unimatrix-test.iam.gserviceaccount.com"), Some(FCM_SCOPE)));
        assert_eq!((claims["aud"].as_str(), claims["exp"].as_i64()), (Some("https://oauth2.example/token"), Some(4_600)));
        let public = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, fcm.key.public().as_ref().to_vec());
        let signature = BASE64URL_NOPAD.decode(parts[2].as_bytes()).unwrap();
        public.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature).unwrap();
        assert!(Push::fcm("{}").is_err());
        assert!(!Push::none().delivers("fcm") && push.delivers("fcm") && !push.delivers("apns"));
    }
}
