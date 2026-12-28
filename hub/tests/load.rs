//! How much one Task Hub carries.
//!
//!     cargo test -p unimatrix-hub --release --test load -- --ignored --nocapture
//!
//! This starts the real Task Hub program, with a database on disk, and plays
//! `LOAD_USERS` users against it (default 1000). Each has one machine and one
//! App. Both hold a call open and the machine checks in every ten seconds, as
//! the programs do. The devices run on the same computer as the Task Hub and
//! share its processor, so what it reports is a lower bound. `LOAD_SOAK=300`
//! adds five quiet minutes at the end, to watch the Task Hub's memory settle.

use rusqlite::params;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;
use unimatrix_protocol::{PollRequest, PollResponse, RelayBatch, RelayReceive, RelaySend, Sealed};
use uuid::Uuid;

const CHECK_IN: Duration = Duration::from_secs(10);
/// About the size of a sealed list of Cards.
const MESSAGE_CHARS: usize = 2048;

struct User {
    machine: Uuid,
    machine_token: String,
    app: Uuid,
    session: String,
}

/// The Task Hub program, stopped when the test ends.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct World {
    base: String,
    http: Vec<reqwest::Client>,
    /// Calls being held open right now.
    held: AtomicUsize,
    /// What went wrong, and how often.
    failures: Mutex<HashMap<String, usize>>,
    check_ins: Mutex<Vec<Duration>>,
}

impl World {
    async fn post<T: serde::de::DeserializeOwned>(&self, user: usize, path: &str, token: &str, body: &impl Serialize) -> Option<T> {
        let http = &self.http[user % self.http.len()];
        let answer = match http.post(format!("{}{path}", self.base)).bearer_auth(token).json(body).send().await {
            Ok(response) if response.status().is_success() => response.json().await.map_err(|error| format!("{path}: {error}")),
            Ok(response) => Err(format!("{path}: {} {}", response.status(), response.text().await.unwrap_or_default())),
            Err(error) => Err(format!("{path}: {}", cause(&error))),
        };
        match answer {
            Ok(answer) => Some(answer),
            Err(reason) => {
                *self.failures.lock().unwrap().entry(reason).or_default() += 1;
                None
            }
        }
    }

    /// Holds a call open for a device and hands on what arrives, again and again.
    async fn listen(&self, index: usize, token: &str, device: Option<Uuid>, mut arrived: impl FnMut(Sealed) -> Option<Sealed>) {
        let mut received = Vec::new();
        loop {
            let request = RelayReceive { ephemeral: false, device, received: std::mem::take(&mut received), wait: true };
            self.held.fetch_add(1, Ordering::Relaxed);
            let batch: Option<RelayBatch> = self.post(index, "/v1/relay/receive", token, &request).await;
            self.held.fetch_sub(1, Ordering::Relaxed);
            let Some(batch) = batch else {
                tokio::time::sleep(unimatrix_protocol::retry_delay()).await;
                continue;
            };
            for item in batch.messages {
                received.push(item.id);
                if let Some(reply) = arrived(item.message) {
                    let _: Option<serde_json::Value> = self.post(index, "/v1/relay/send", token, &RelaySend { message: reply }).await;
                }
            }
        }
    }
}

/// The innermost reason a call failed, which is the one worth counting.
fn cause(error: &dyn std::error::Error) -> String {
    match error.source() {
        Some(inner) => cause(inner),
        None => error.to_string(),
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as i64)
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Writes the users straight into the Task Hub's database before it starts: each machine and App
/// registered and paired, naming each other, as registering and pairing through the front door
/// would leave them.
fn users(path: &str, count: usize) -> Vec<User> {
    drop(unimatrix_hub::Hub::open(path).unwrap());
    let mut db = rusqlite::Connection::open(path).unwrap();
    let tx = db.transaction().unwrap();
    let users = (0..count)
        .map(|_| {
            let token = || format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            let user = User { machine: Uuid::new_v4(), machine_token: token(), app: Uuid::new_v4(), session: token() };
            tx.execute(
                "INSERT INTO machines (id, public_key, name, token_hash, last_seen) VALUES (?1, 'k', 'M', ?2, ?3)",
                params![user.machine.to_string(), token_hash(&user.machine_token), now()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO apps (id, public_key, token_hash, created_at) VALUES (?1, 'k', ?2, ?3)",
                params![user.app.to_string(), token_hash(&user.session), now()],
            )
            .unwrap();
            for (owner, peer) in [(user.machine, user.app), (user.app, user.machine)] {
                tx.execute("INSERT INTO links (owner_id, peer_id) VALUES (?1, ?2)", params![owner.to_string(), peer.to_string()]).unwrap();
            }
            user
        })
        .collect();
    tx.commit().unwrap();
    users
}

/// The memory a program holds, in megabytes.
fn memory_mb(process: u32) -> Option<u64> {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {process}");
        let output = std::process::Command::new("tasklist").args(["/FI", &filter, "/FO", "CSV", "/NH"]).output().ok()?;
        let line = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let digits: String = line.rsplit("\",\"").next()?.chars().filter(char::is_ascii_digit).collect();
        Some(digits.parse::<u64>().ok()? / 1024)
    }
    #[cfg(not(windows))]
    {
        let status = std::fs::read_to_string(format!("/proc/{process}/status")).ok()?;
        let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
        Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? / 1024)
    }
}

/// How many seconds of processor a program has used so far.
fn processor_seconds(process: u32) -> Option<f64> {
    #[cfg(windows)]
    {
        let ask = format!("(Get-Process -Id {process}).TotalProcessorTime.TotalMilliseconds");
        let output = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ask]).output().ok()?;
        let digits: String = String::from_utf8_lossy(&output.stdout).trim().chars().take_while(char::is_ascii_digit).collect();
        Some(digits.parse::<f64>().ok()? / 1000.0)
    }
    #[cfg(not(windows))]
    {
        let stat = std::fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
        // After the program's name come its state and ten more figures, then
        // its time in user and in system mode, in hundredths of a second.
        let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        Some((fields.get(11)?.parse::<f64>().ok()? + fields.get(12)?.parse::<f64>().ok()?) / 100.0)
    }
}

fn report(name: &str, mut times: Vec<Duration>, lost: usize, over: Duration) {
    times.sort();
    let at = |share: f64| times.get(((times.len() as f64 * share) as usize).min(times.len().saturating_sub(1))).copied().unwrap_or_default();
    println!(
        "{name:<28} {:>8} done {:>7.0}/s   half within {:>6.1} ms   99% within {:>7.1} ms   slowest {:>7.1} ms   lost {lost}",
        times.len(),
        times.len() as f64 / over.as_secs_f64(),
        at(0.50).as_secs_f64() * 1000.0,
        at(0.99).as_secs_f64() * 1000.0,
        at(1.0).as_secs_f64() * 1000.0,
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a load test, run when asked for"]
async fn load() {
    let count: usize = std::env::var("LOAD_USERS").ok().and_then(|value| value.parse().ok()).unwrap_or(1000);
    let dir = std::env::temp_dir().join(format!("unimatrix-load-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let database = dir.join("hub.db").to_string_lossy().to_string();
    let users = Arc::new(users(&database, count));

    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let hub = Running(
        std::process::Command::new(env!("CARGO_BIN_EXE_unimatrix-hub"))
            .env("HUB_DB", &database)
            .env("HUB_ADDR", format!("127.0.0.1:{port}"))
            .env("RUST_LOG", "warn")
            .spawn()
            .expect("the Task Hub starts"),
    );
    let process = hub.0.id();
    let client = || reqwest::Client::builder().timeout(Duration::from_secs(40)).no_proxy().build().unwrap();
    let world = Arc::new(World {
        base: format!("http://127.0.0.1:{port}"),
        http: (0..16).map(|_| client()).collect(),
        held: AtomicUsize::new(0),
        failures: Mutex::default(),
        check_ins: Mutex::default(),
    });
    let started = Instant::now();
    while world.http[0].get(format!("{}/health", world.base)).send().await.is_err() {
        assert!(started.elapsed() < Duration::from_secs(15), "the Task Hub did not start");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let before = memory_mb(process);

    // Every App holds a call open, and passes what arrives to whoever asked.
    let mut answers = Vec::new();
    for index in 0..count {
        let (sender, receiver) = mpsc::unbounded_channel::<String>();
        answers.push(Some(receiver));
        let (world, users) = (world.clone(), users.clone());
        tokio::spawn(async move {
            let user = &users[index];
            world
                .listen(index, &user.session, Some(user.app), |message| {
                    let _ = sender.send(message.content);
                    None
                })
                .await
        });
    }
    // Every machine holds one too, answers what it is sent, and checks in.
    for index in 0..count {
        {
            let (world, users) = (world.clone(), users.clone());
            tokio::spawn(async move {
                let user = &users[index];
                world
                    .listen(index, &user.machine_token, None, |message| {
                        Some(Sealed { from: user.machine, to: message.from, key: message.key, content: message.content, alert: false })
                    })
                    .await
            });
        }
        let (world, users) = (world.clone(), users.clone());
        tokio::spawn(async move {
            let user = &users[index];
            tokio::time::sleep(CHECK_IN.mul_f64(index as f64 / count as f64)).await;
            loop {
                let request = PollRequest { name: "M".to_string(), sealing_key: "k".to_string(), trusted_apps: vec![user.app], ..PollRequest::default() };
                let started = Instant::now();
                if world.post::<PollResponse>(index, "/v1/machine/poll", &user.machine_token, &request).await.is_some() {
                    world.check_ins.lock().unwrap().push(started.elapsed());
                }
                tokio::time::sleep(CHECK_IN).await;
            }
        });
    }

    // They all arrive in the same moment, as they would after the Task Hub
    // restarts. Give those that were turned away time to come back.
    let arriving = Instant::now();
    while world.held.load(Ordering::Relaxed) < 2 * count && arriving.elapsed() < Duration::from_secs(30) {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let turned_away: usize = world.failures.lock().unwrap().drain().map(|(_, times)| times).sum();
    println!(
        "\n{count} users: {} calls held open {:.1} s after all of them arrived at once, {turned_away} of them at a second try or later",
        world.held.load(Ordering::Relaxed),
        arriving.elapsed().as_secs_f64(),
    );
    tokio::time::sleep(Duration::from_secs(3)).await;
    if let (Some(before), Some(after)) = (before, memory_mb(process)) {
        println!("the Task Hub's memory: {after} MB, {before} MB before anyone connected");
    }

    // An App asks its machine something and waits for the answer: two sealed
    // messages through the Task Hub.
    let run = |name: &'static str, lasting: Duration, every: Option<Duration>, mut answers: Vec<Option<mpsc::UnboundedReceiver<String>>>| {
        let (world, users) = (world.clone(), users.clone());
        async move {
            let used_before = processor_seconds(process);
            let started = Instant::now();
            let mut tasks = Vec::new();
            for index in 0..count {
                let mut inbox = answers[index].take().unwrap();
                let (world, users) = (world.clone(), users.clone());
                tasks.push(tokio::spawn(async move {
                    let user = &users[index];
                    let (mut times, mut lost, mut number) = (Vec::new(), 0usize, 0u64);
                    if let Some(every) = every {
                        tokio::time::sleep(every.mul_f64(index as f64 / count as f64)).await;
                    }
                    while started.elapsed() < lasting {
                        number += 1;
                        let tag = format!("{number:016}");
                        let content = format!("{tag}{}", "x".repeat(MESSAGE_CHARS - tag.len()));
                        let message = Sealed { from: user.app, to: user.machine, key: "k".repeat(64), content, alert: false };
                        let asked = Instant::now();
                        let _: Option<serde_json::Value> = world.post(index, "/v1/relay/send", &user.session, &RelaySend { message }).await;
                        let answered = tokio::time::timeout(Duration::from_secs(10), async {
                            while let Some(content) = inbox.recv().await {
                                if content.starts_with(&tag) {
                                    return true;
                                }
                            }
                            false
                        })
                        .await;
                        match answered {
                            Ok(true) => times.push(asked.elapsed()),
                            _ => lost += 1,
                        }
                        if let Some(every) = every {
                            tokio::time::sleep(every).await;
                        }
                    }
                    (times, lost, inbox)
                }));
            }
            let (mut times, mut lost) = (Vec::new(), 0);
            for (index, task) in tasks.into_iter().enumerate() {
                let (mine, missing, inbox) = task.await.unwrap();
                times.extend(mine);
                lost += missing;
                answers[index] = Some(inbox);
            }
            let (lasted, questions) = (started.elapsed(), times.len());
            report(name, times, lost, lasted);
            let check_ins = std::mem::take(&mut *world.check_ins.lock().unwrap());
            let checked_in = check_ins.len();
            report("  check-ins meanwhile", check_ins, 0, lasted);
            if let (Some(before), Some(after)) = (used_before, processor_seconds(process)) {
                let used = (after - before).max(0.001);
                println!(
                    "  the Task Hub's processor: {used:.1} s in {:.0} s, so one second of one core carries {:.0} questions with {:.0} check-ins",
                    lasted.as_secs_f64(),
                    questions as f64 / used,
                    checked_in as f64 / used,
                );
            }
            let mut failures: Vec<(String, usize)> = world.failures.lock().unwrap().drain().collect();
            failures.sort_by_key(|(_, times)| std::cmp::Reverse(*times));
            for (reason, times) in failures.iter().take(6) {
                println!("  failed {times} x {}", reason.chars().take(200).collect::<String>());
            }
            if let Some(memory) = memory_mb(process) {
                println!("  the Task Hub's memory: {memory} MB");
            }
            answers
        }
    };

    world.check_ins.lock().unwrap().clear();
    let quiet = Some(Duration::from_secs(5));
    let answers = run("one question every 5 s each", Duration::from_secs(20), quiet, answers).await;
    let answers = run("as many as they can", Duration::from_secs(10), None, answers).await;
    // Whatever the rush left behind should not grow, and the calm should return.
    let answers = run("as many as they can, again", Duration::from_secs(10), None, answers).await;
    let mut answers = run("one question every 5 s each", Duration::from_secs(20), quiet, answers).await;
    // `LOAD_SOAK` keeps the calm going for that many seconds more, to show that memory settles.
    let soak: u64 = std::env::var("LOAD_SOAK").ok().and_then(|value| value.parse().ok()).unwrap_or(0);
    for _ in 0..soak / 30 {
        answers = run("one question every 5 s each", Duration::from_secs(30), quiet, answers).await;
    }
    println!();
    drop(hub);
    let _ = std::fs::remove_dir_all(&dir);
}
