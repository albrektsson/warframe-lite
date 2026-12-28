//! Shared admission and cooldowns for all warframe.market endpoints.
use crate::{
    cache,
    config::Config,
    rate_limit::{retry_at, Budget},
};
use anyhow::{ensure, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs::File,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Standard,
    Conservative,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Reward,
    Picker,
    Browser,
    Auction,
    Background,
}

const STATE: &str = "budget.json";
static HITS: AtomicU64 = AtomicU64::new(0);
static SHARED: AtomicU64 = AtomicU64::new(0);
static PENDING: AtomicU64 = AtomicU64::new(0);
static SENT: AtomicU64 = AtomicU64::new(0);
static QUEUES: [tokio::sync::Mutex<()>; 5] = [const { tokio::sync::Mutex::const_new(()) }; 5];

pub fn hit() {
    HITS.fetch_add(1, Ordering::Relaxed);
}

struct Waiting;
impl Drop for Waiting {
    fn drop(&mut self) {
        PENDING.fetch_sub(1, Ordering::Relaxed);
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn directory() -> Result<PathBuf> {
    let dir = cache::cache_dir()?.join("market");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn file(dir: &Path, name: &str) -> Result<File> {
    Ok(File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(name))?)
}

fn exclusive(dir: &Path, name: &str) -> Result<Option<File>> {
    let f = file(dir, name)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

fn read(dir: &Path) -> Result<Budget> {
    match std::fs::read(dir.join(STATE)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Budget::default()),
        Err(e) => Err(e.into()),
    }
}

fn write(dir: &Path, b: &Budget) -> Result<()> {
    cache::write_atomic(&dir.join(STATE), &serde_json::to_vec(b)?)
}

fn update(dir: &Path, change: impl FnOnce(&mut Budget)) -> Result<()> {
    let gate = file(dir, "gate")?;
    gate.lock()?;
    let mut b = read(dir)?;
    change(&mut b);
    write(dir, &b)
}

pub fn reward_screen() {
    if let Err(e) = directory().and_then(|dir| update(&dir, |b| b.reward_screen(now()))) {
        tracing::warn!("pausing market prewarm: {e:#}");
    }
}

pub fn resume_after_forbidden() -> Result<()> {
    update(&directory()?, |b| b.blocked = false)
}

#[derive(Clone)]
pub struct Stats {
    pub total: u64,
    pub last_minute: usize,
    pub limited: u64,
    pub paused_secs: u64,
    pub blocked: bool,
    pub reduced: bool,
    pub status: u16,
    pub pending: u64,
    pub hits: u64,
    pub shared: u64,
    pub sent: u64,
}

pub fn stats() -> Result<Stats> {
    let b = read(&directory()?)?;
    let t = now();
    Ok(Stats {
        total: b.requests,
        last_minute: b
            .recent
            .iter()
            .filter(|&&v| t.saturating_sub(v) < 60000)
            .count(),
        limited: b.limited,
        paused_secs: b.pause.saturating_sub(t).div_ceil(1000),
        blocked: b.blocked,
        reduced: b.reduced_until > t,
        status: b.last_status,
        pending: PENDING.load(Ordering::Relaxed),
        hits: HITS.load(Ordering::Relaxed),
        shared: SHARED.load(Ordering::Relaxed),
        sent: SENT.load(Ordering::Relaxed),
    })
}

pub struct Permit {
    dir: PathBuf,
    pub(crate) kind: Kind,
    used: std::sync::atomic::AtomicBool,
    _slot: File,
    _key: File,
}

impl Permit {
    pub(crate) async fn json<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T> {
        static HTTP: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
            crate::client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .build()
                .expect("market client")
        });
        ensure!(
            !self.used.swap(true, Ordering::Relaxed),
            "market permit already used"
        );
        let response = HTTP.execute(request.build()?).await;
        let status = response.as_ref().map_or(0, |r| r.status().as_u16());
        let retry = response
            .as_ref()
            .ok()
            .filter(|r| !r.status().is_success())
            .and_then(|r| r.headers().get(reqwest::header::RETRY_AFTER))
            .and_then(|h| h.to_str().ok())
            .and_then(|s| retry_at(s, now()));
        update(&self.dir, |b| b.record(now(), status, retry))?;
        if matches!(status, 403 | 429 | 509) {
            tracing::warn!("market HTTP {status}, automatic requests suspended");
        }
        Ok(response?.error_for_status()?.json().await?)
    }
}

fn slot(dir: &Path, reduced: bool) -> Result<Option<File>> {
    if reduced {
        if exclusive(dir, "slot1")?.is_none() {
            return Ok(None);
        }
        return exclusive(dir, "slot0");
    }
    if let Some(first) = exclusive(dir, "slot0")? {
        return Ok(Some(first));
    }
    exclusive(dir, "slot1")
}

fn key_lock(dir: &Path, key: &str) -> Result<Option<File>> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    exclusive(dir, &format!("key-{:02x}", h.finish() % 256))
}

fn check_mode(kind: Kind) -> Result<Mode> {
    let mode = Config::load(&Config::default_path()?)?.market_mode;
    ensure!(mode != Mode::Offline, "market offline mode");
    ensure!(
        kind != Kind::Background || mode == Mode::Standard,
        "prewarming disabled"
    );
    Ok(mode)
}

enum Admission {
    Wait(u64),
    Cached,
    Ready(Permit),
}

fn attempt(
    dir: &Path,
    kind: Kind,
    key: &str,
    fresh: &mut impl FnMut() -> bool,
) -> Result<Admission> {
    let busy = Admission::Wait(30);
    let Some(_gate) = exclusive(dir, "gate")? else {
        return Ok(busy);
    };
    let mut b = read(dir)?;
    let t = now();
    ensure!(!b.blocked, "market suspended after HTTP 403");
    ensure!(b.pause <= t, "market cooling down");
    let wait = b.ready(kind).saturating_sub(t);
    if wait > 0 {
        return Ok(Admission::Wait(wait.min(1000)));
    }
    for i in 0..kind as usize {
        if i == Kind::Auction as usize && b.ready(Kind::Auction) > t {
            continue;
        }
        if exclusive(dir, &format!("waiting-{i}"))?.is_none() {
            return Ok(busy);
        }
    }
    let Some(slot) = slot(dir, b.reduced_until > t)? else {
        return Ok(busy);
    };
    let Some(lock) = key_lock(dir, key)? else {
        return Ok(busy);
    };
    if fresh() {
        return Ok(Admission::Cached);
    }
    let mode = check_mode(kind)?;
    b.reserve(now(), kind, mode);
    write(dir, &b)?;
    SENT.fetch_add(1, Ordering::Relaxed);
    Ok(Admission::Ready(Permit {
        dir: dir.to_owned(),
        kind,
        used: std::sync::atomic::AtomicBool::new(false),
        _slot: slot,
        _key: lock,
    }))
}

/// The key remains locked until the validated result is published to disk.
pub async fn acquire(
    kind: Kind,
    key: &str,
    mut fresh: impl FnMut() -> bool,
) -> Result<Option<Permit>> {
    if !fresh() {
        check_mode(kind)?;
        let dir = directory()?;
        PENDING.fetch_add(1, Ordering::Relaxed);
        let _waiting = Waiting;
        let priority = kind as usize;
        let _turn = QUEUES[priority].lock().await;
        let marker = file(&dir, &format!("waiting-{priority}"))?;
        marker.lock_shared()?;
        while !fresh() {
            match attempt(&dir, kind, key, &mut fresh)? {
                Admission::Ready(permit) => return Ok(Some(permit)),
                Admission::Cached => break,
                Admission::Wait(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
            }
        }
    }
    hit();
    SHARED.fetch_add(1, Ordering::Relaxed);
    Ok(None)
}

/// Serialize catalogue refreshes through publication of the validated data.
pub async fn load_catalogue<V, F>(
    name: &str,
    ttl: Duration,
    fetch: impl FnOnce() -> F,
) -> Result<(V, cache::Origin)>
where
    V: Serialize + DeserializeOwned,
    F: std::future::Future<Output = Result<V>>,
{
    let lock = async {
        let dir = directory()?;
        loop {
            if let Some(lock) = exclusive(&dir, &format!("{name}.lock"))? {
                return Ok::<_, anyhow::Error>(lock);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let guard = tokio::time::timeout(Duration::from_secs(20), lock).await;
    let result = cache::load_or_fetch(name, ttl, || async {
        ensure!(matches!(guard, Ok(Ok(_))), "catalogue refresh unavailable");
        fetch().await
    })
    .await;
    drop(guard);
    if matches!(result, Ok((_, cache::Origin::Cache { .. }))) {
        hit();
    }
    result
}

pub(crate) async fn catalogue<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
    key: &str,
) -> Result<T> {
    let permit = acquire(Kind::Browser, key, || false)
        .await?
        .expect("no cache callback");
    permit.json(request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn processes_share_admission_and_recheck_prices() {
        const CHILD: &str = "WF_TEST_MARKET_CHILD";
        if let Ok(action) = std::env::var(CHILD) {
            let dir = directory().unwrap();
            let cache = cache::KeyedCache::<u32>::load("test-prices.json");
            let lookup = || {
                acquire(Kind::Browser, "part", || {
                    cache.refresh();
                    cache.get("part").is_some()
                })
            };
            match action.as_str() {
                "writer" => {
                    let _permit = lookup().await.unwrap().unwrap();
                    std::fs::write(dir.join("started"), "").unwrap();
                    tokio::time::sleep(Duration::from_millis(650)).await;
                    cache.put("part", 42);
                    cache.save();
                }
                "reader" => {
                    assert!(lookup().await.unwrap().is_none());
                    assert_eq!(cache.get("part").unwrap().value, 42);
                    let permit = acquire(Kind::Reward, "other", || false)
                        .await
                        .unwrap()
                        .unwrap();
                    let b = read(&dir).unwrap();
                    assert_eq!(b.requests, 2);
                    assert!(b.recent[1] - b.recent[0] >= 500);
                    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let url = format!("http://{}/test", listener.local_addr().unwrap());
                    let server = async {
                        let (mut socket, _) = listener.accept().await.unwrap();
                        let mut headers = tokio::io::BufReader::new(&mut socket).lines();
                        let mut identified = false;
                        while let Some(line) = headers.next_line().await.unwrap() {
                            if line.is_empty() {
                                break;
                            }
                            identified |= line.contains("github.com/albrektsson/warframe-lite");
                        }
                        assert!(identified);
                        socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 600\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                    };
                    let request = permit.json::<u32>(crate::http_client().get(url));
                    let (_, result) = tokio::time::timeout(Duration::from_secs(5), async {
                        tokio::join!(server, request)
                    })
                    .await
                    .unwrap();
                    assert!(result.is_err());
                    assert!(stats().unwrap().paused_secs > 500);
                }
                "restart" => {
                    assert!(acquire(Kind::Auction, "next", || false).await.is_err());
                    assert_eq!(stats().unwrap().total, 2);
                    assert!(stats().unwrap().paused_secs > 0);
                }
                "offline" => {
                    update(&dir, |b| *b = Budget::default()).unwrap();
                    let config = Config {
                        market_mode: Mode::Offline,
                        ..Default::default()
                    };
                    config.save(&Config::default_path().unwrap()).unwrap();
                    for kind in [
                        Kind::Reward,
                        Kind::Picker,
                        Kind::Auction,
                        Kind::Browser,
                        Kind::Background,
                    ] {
                        assert!(acquire(kind, "missing", || false).await.is_err());
                    }
                    assert!(lookup().await.unwrap().is_none());
                    assert_eq!(stats().unwrap().total, 0);
                }
                _ => panic!("unexpected child"),
            }
            return;
        }
        let root = std::env::temp_dir().join(format!(
            "wf-queue-{}-{}",
            std::process::id(),
            fastrand::u64(..)
        ));
        let spawn = |action: &str| {
            let _guard = crate::PROCESS_LOCK_TEST.lock().unwrap_or_else(|e| e.into_inner());
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "market_queue::tests::processes_share_admission_and_recheck_prices",
                ])
                .env("XDG_CACHE_HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .env("NO_PROXY", "127.0.0.1")
                .env(CHILD, action)
                .arg("--nocapture")
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut writer = spawn("writer");
        let start = std::time::Instant::now();
        while !root.join("warframe-lite/market/started").exists() {
            assert!(start.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut reader = spawn("reader");
        assert!(writer.wait().unwrap().success());
        assert!(reader.wait().unwrap().success());
        for action in ["restart", "offline"] {
            assert!(spawn(action).wait().unwrap().success());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn locks_bound_concurrency_and_release_on_drop() {
        let _guard = crate::PROCESS_LOCK_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "wf-budget-{}-{}",
            std::process::id(),
            fastrand::u64(..)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let a = slot(&dir, false).unwrap().unwrap();
        let b = slot(&dir, false).unwrap().unwrap();
        assert!(slot(&dir, false).unwrap().is_none());
        drop(a);
        assert!(slot(&dir, true).unwrap().is_none());
        drop(b);
        assert!(slot(&dir, true).unwrap().is_some());
        let key = key_lock(&dir, "pc/item").unwrap().unwrap();
        assert!(key_lock(&dir, "pc/item").unwrap().is_none());
        drop(key);
        assert!(key_lock(&dir, "pc/item").unwrap().is_some());
        update(&dir, |b| b.record(5, 429, None)).unwrap();
        assert_eq!(read(&dir).unwrap().pause, 300005);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
