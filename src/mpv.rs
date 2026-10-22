use anyhow::{Context, anyhow, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::fmt::Display;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, WriteHalf};
use tokio::process::Child;
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::{process, time};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, trace, warn};

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

#[cfg(target_os = "windows")]
mod mpv_platform {
    use super::unix_timestamp;
    use std::path::PathBuf;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
    pub type Stream = NamedPipeClient;
    pub async fn connect(path: &PathBuf) -> Result<Stream, ()> {
        let opts = ClientOptions::new();
        opts.open(path).or(Err(()))
    }
    pub fn generate_ipc_path() -> PathBuf {
        format!("\\\\.\\pipe\\mpv_ipc_{}", unix_timestamp()).into()
    }
    pub fn default_mpv_bin() -> PathBuf {
        "mpv.exe".into()
    }
}
#[cfg(not(target_os = "windows"))]
mod mpv_platform {
    use super::unix_timestamp;
    use std::path::PathBuf;
    use tokio::net::UnixStream;
    pub type Stream = UnixStream;
    pub async fn connect(path: &PathBuf) -> Result<Stream, ()> {
        UnixStream::connect(&path).await.or(Err(()))
    }
    pub fn generate_ipc_path() -> PathBuf {
        let dir = std::env::temp_dir();
        dir.join(format!("mpv_ipc_{}.sock", unix_timestamp()))
    }
    pub fn default_mpv_bin() -> PathBuf {
        "mpv".into()
    }
}

#[derive(Serialize, Deserialize)]
struct MpvCommand {
    request_id: usize,
    command: serde_json::Value,
}

#[derive(Serialize, Deserialize, Debug)]
struct MpvResponse {
    request_id: usize,
    data: MpvDataOption,
    error: String,
}

type LockedMpvIdMap<T> = Arc<Mutex<HashMap<usize, T>>>;
type MpvDataOption = Option<serde_json::Value>;

#[derive(Clone, Default)]
pub struct MpvSpawnOptions {
    pub mpv_path: Option<PathBuf>,
    pub ipc_path: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    pub inherit_stdout: bool,
    pub vo: Option<String>,
}

pub struct MpvIpc {
    shutdown: CancellationToken,
    writer: WriteHalf<mpv_platform::Stream>,
    request_id: usize,
    requests: LockedMpvIdMap<oneshot::Sender<anyhow::Result<serde_json::Value>>>,
    #[allow(dead_code)]
    event_handlers: Arc<Mutex<HashMap<String, Vec<mpsc::Sender<serde_json::Value>>>>>,
    observers: LockedMpvIdMap<mpsc::Sender<MpvDataOption>>,
    tasks: Vec<JoinHandle<()>>,
    child: Option<Child>,
}

impl MpvIpc {
    /// Attach to an existing mpv IPC socket.
    pub async fn connect(ipc_path: &PathBuf) -> anyhow::Result<Self> {
        debug!(?ipc_path, "mpv: connecting to IPC socket");
        // Retry before giving up
        let (mut line_reader, writer): (Lines<_>, WriteHalf<_>) = async {
            for n in 0..10 {
                if n > 0 {
                    debug!(attempt = n, "mpv: retrying connection");
                    time::sleep(Duration::from_millis(100) * n).await;
                }
                if let Ok(stream) = mpv_platform::connect(ipc_path).await {
                    let (reader, writer) = io::split(stream);
                    let line_reader = BufReader::new(reader).lines();
                    debug!("mpv: connected to IPC socket");
                    return Ok((line_reader, writer));
                }
            }
            error!("mpv: failed to connect after 10 retries");
            bail!("failed to connect to mpv socket");
        }
        .await?;

        let requests = Arc::new(Mutex::new(HashMap::<
            usize,
            oneshot::Sender<anyhow::Result<serde_json::Value>>,
        >::new()));
        let observers = Arc::new(Mutex::new(
            HashMap::<usize, mpsc::Sender<MpvDataOption>>::new(),
        ));
        let event_handlers = Arc::new(Mutex::new(HashMap::<
            String,
            Vec<mpsc::Sender<serde_json::Value>>,
        >::new()));
        let shutdown = CancellationToken::new();

        let shutdown_ref = shutdown.clone();
        let requests_ref = requests.clone();
        let observers_ref = observers.clone();
        let event_handlers_ref = event_handlers.clone();
        let mpv_ipc_task = tokio::spawn(async move {
            debug!("mpv: IPC reader task started");
            loop {
                let res = tokio::select! {
                    line = line_reader.next_line() => { line },
                    _ = shutdown_ref.cancelled() => {
                        break;
                    }
                };
                let line = match res {
                    Ok(Some(line)) => line,
                    Ok(None) => {
                        warn!("mpv: IPC connection lost (no more lines)");
                        shutdown_ref.cancel();
                        if let Some(list) = event_handlers_ref.lock().await.get("shutdown") {
                            for handler in list {
                                if handler.send(json!({"event": "shutdown"})).await.is_err() {
                                    debug!("mpv: shutdown listener dropped");
                                }
                            }
                        }
                        break;
                    }
                    Err(e) => {
                        warn!(?e, "mpv: IPC read error");
                        shutdown_ref.cancel();
                        break;
                    }
                };

                let json = match serde_json::from_str::<serde_json::Value>(&line) {
                    Ok(json) => json,
                    Err(e) => {
                        warn!(?e, "mpv: invalid JSON from IPC");
                        continue;
                    }
                };
                if let Ok(mpv_resp) = MpvResponse::deserialize(&json) {
                    if let Some(tx) = requests_ref.lock().await.remove(&mpv_resp.request_id) {
                        let reply = if mpv_resp.error == "success" {
                            Ok(mpv_resp.data.unwrap_or(serde_json::Value::Null))
                        } else {
                            Err(anyhow!(mpv_resp.error))
                        };
                        if tx.send(reply).is_err() {
                            debug!("mpv: request listener dropped");
                        }
                    }
                } else if let Some(event) = json
                    .as_object()
                    .and_then(|j| j.get("event"))
                    .and_then(|j| j.as_str())
                {
                    trace!(event, "mpv: received event");
                    if let Some(list) = event_handlers_ref.lock().await.get(event) {
                        for handler in list {
                            if handler.send(json.clone()).await.is_err() {
                                debug!(event, "mpv: event listener dropped");
                            }
                        }
                    }
                    if event == "property-change"
                        && let Some(obj) = json.as_object()
                        && let Some(id) = obj.get("id").and_then(|v| v.as_u64())
                    {
                        let observer = observers_ref.lock().await.get(&(id as usize)).cloned();
                        if let Some(tx) = observer
                            && tx.send(obj.get("data").cloned()).await.is_err()
                        {
                            debug!(id, "mpv: property observer dropped");
                        }
                    }
                    if event == "shutdown" {
                        shutdown_ref.cancel();
                        break;
                    }
                }
            }
        });

        Ok(Self {
            shutdown,
            writer,
            request_id: 0,
            requests,
            observers,
            event_handlers,
            tasks: vec![mpv_ipc_task],
            child: None,
        })
    }

    /// Spawn a new mpv process and attach to it.
    pub async fn spawn(opt: &MpvSpawnOptions, audio_only: bool) -> anyhow::Result<Self> {
        let mpv_path = opt
            .mpv_path
            .as_ref()
            .map(std::borrow::Cow::Borrowed)
            .unwrap_or_else(|| std::borrow::Cow::Owned(mpv_platform::default_mpv_bin()));
        let ipc_path = opt
            .ipc_path
            .as_ref()
            .map(std::borrow::Cow::Borrowed)
            .unwrap_or_else(|| std::borrow::Cow::Owned(mpv_platform::generate_ipc_path()));
        let mut args = vec![
            "--idle".to_owned(),
            "--input-ipc-server=".to_owned() + &ipc_path.to_string_lossy(),
        ];
        if audio_only {
            args.push("--no-video".to_string());
        } else if let Some(vo) = &opt.vo {
            args.push(format!("--vo={vo}"));
        }
        if let Some(config_dir) = &opt.config_dir {
            args.push("--config-dir=".to_owned() + &config_dir.to_string_lossy());
        }
        // mpv's own log (vo errors, track info): stderr is nulled, so this
        // file is the only witness of the mpv side. Overwritten per spawn.
        let mpv_log = std::env::temp_dir().join("ytrs-mpv.log");
        args.push("--log-file=".to_owned() + &mpv_log.to_string_lossy());
        debug!(
            ?mpv_path,
            ?ipc_path,
            ?args,
            ?mpv_log,
            audio_only,
            "mpv: spawning process"
        );
        let stdout_mode = || {
            if opt.inherit_stdout {
                Stdio::inherit()
            } else {
                Stdio::null()
            }
        };
        let child = process::Command::new(mpv_path.as_ref())
            .args(&args)
            .stdin(Stdio::null())
            .stdout(stdout_mode())
            .stderr(stdout_mode())
            .spawn()
            .context("Failed to spawn mpv process")?;
        let child_pid = child.id();
        debug!(?child_pid, "mpv: process spawned");

        // Connect
        let mut sself = Self::connect(&ipc_path).await?;
        sself.child = Some(child);

        // Sanity check
        debug!("mpv: running sanity check (get pid)");
        let ipc_pid = sself.get_prop::<u32>("pid").await?;
        if let Some(child_pid) = child_pid
            && ipc_pid != child_pid
        {
            warn!(ipc_pid, child_pid, "mpv: IPC pid mismatch");
        }
        debug!(ipc_pid, ?child_pid, "mpv: sanity check done");

        Ok(sself)
    }

    pub async fn running(&self) -> bool {
        !self.shutdown.is_cancelled()
    }

    /// Send a command to mpv and wait for a reply.
    /// This should not be used to `quit` because it will never receive a reply. Use the `quit` function instead.
    pub async fn send_command(
        &mut self,
        cmd: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        if self.shutdown.is_cancelled() {
            warn!("send_command: mpv already shut down");
            bail!("mpv instance has shut down");
        }
        let (tx, rx) = oneshot::channel::<anyhow::Result<serde_json::Value>>();
        self.request_id += 1;
        self.requests.lock().await.insert(self.request_id, tx);
        let str = serde_json::to_string(&MpvCommand {
            request_id: self.request_id,
            command: cmd.clone(),
        })
        .context("failed to serialize mpv command")?;
        trace!(req_id = self.request_id, ?cmd, "send_command: sending");
        self.writer.write_all((str + "\n").as_bytes()).await?;
        tokio::select! {
            result = rx => {
                match &result {
                    Ok(Ok(_val)) => trace!(req_id = self.request_id, "send_command: success"),
                    Ok(Err(e)) => warn!(req_id = self.request_id, ?e, "send_command: error response"),
                    Err(e) => error!(req_id = self.request_id, ?e, "send_command: channel error"),
                }
                result?
            }
            _ = self.shutdown.cancelled() => {
                warn!(req_id = self.request_id, "send_command: mpv shutdown during wait");
                bail!("mpv shutdown")
            }
        }
    }

    fn abort_tasks(&mut self) {
        for handle in &self.tasks {
            handle.abort();
        }
        self.tasks.clear();
    }

    /// Shuts down the mpv player and disconnects.
    pub async fn quit(&mut self) {
        info!("mpv: quitting");
        self.abort_tasks();
        let quit_fut = self
            .writer
            .write_all(("{\"command\":[\"quit\"]}\n").as_bytes());
        if tokio::time::timeout(Duration::from_secs(2), quit_fut)
            .await
            .is_err()
        {
            warn!("mpv: quit command timed out");
        }
        if let Err(e) = self.writer.shutdown().await {
            debug!(?e, "mpv: IPC shutdown failed");
        }
        if let Some(child) = &mut self.child
            && let Err(e) = child.kill().await
        {
            debug!(?e, "mpv: process kill failed (probably already exited)");
        }
        self.shutdown.cancel();
        info!("mpv: quit complete");
    }

    /// Disconnect from the IPC socket.
    pub async fn disconnect(&mut self) {
        self.abort_tasks();
        if let Err(e) = self.writer.shutdown().await {
            debug!(?e, "mpv: IPC shutdown failed");
        }
        self.shutdown.cancel();
    }

    pub async fn get_prop<T: DeserializeOwned>(&mut self, name: &str) -> anyhow::Result<T> {
        self.send_command(json!(["get_property", name]))
            .await
            .and_then(|json| {
                T::deserialize(json).map_err(|_| anyhow!("failed to deserialize prop"))
            })
    }

    pub async fn set_prop(&mut self, name: &str, value: impl Serialize) -> anyhow::Result<()> {
        trace!(?name, "set_prop");
        self.send_command(json!(["set_property", name, value]))
            .await
            .map(|_| ())
    }

    pub async fn observe_prop<T: 'static + Send + Sync + Clone + DeserializeOwned>(
        &mut self,
        name: impl AsRef<str> + 'static + Send + Sync + Serialize + Display,
        default: T,
    ) -> anyhow::Result<watch::Receiver<T>> {
        debug!(name = %name, "observe_prop: creating observer");
        // Create observer
        self.request_id += 1;
        let id = self.request_id;
        let (json_tx, mut json_rx) = mpsc::channel::<MpvDataOption>(10);
        self.observers.lock().await.insert(id, json_tx);
        self.send_command(json!(["observe_property", id, name]))
            .await?;

        // Create converter
        let init_val = self
            .get_prop(name.as_ref())
            .await
            .unwrap_or_else(|_| default.clone());
        debug!(name = %name, "observe_prop: initial value obtained");
        let (t_tx, t_rx) = watch::channel::<T>(init_val);
        self.tasks.push(tokio::spawn(async move {
            loop {
                match json_rx.recv().await {
                    Some(Some(json)) => {
                        let val = T::deserialize(&json).unwrap_or_else(|_| default.clone());
                        if t_tx.send(val).is_err() {
                            break;
                        }
                    }
                    Some(None) => {
                        if t_tx.send(default.clone()).is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        }));
        Ok(t_rx)
    }
}

impl Drop for MpvIpc {
    fn drop(&mut self) {
        tokio::task::block_in_place(move || {
            tokio::runtime::Handle::current().block_on(async {
                if self.child.is_some() {
                    self.quit().await;
                } else {
                    self.disconnect().await;
                }
            });
        });
    }
}
