use crate::kernel::read_kernel_status;
use crate::state::{AppSnapshot, BackendCmd, SchedMode};
use futures_util::{FutureExt, Sink, SinkExt, StreamExt};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::mpsc::UnboundedSender;
use zbus::{Connection, Result, interface, proxy};

#[proxy(
    interface = "org.scx.Loader",
    default_service = "org.scx.Loader",
    default_path = "/org/scx/Loader"
)]
pub trait ScxLoader {
    /// Starts a scheduler using one of the loader's preset modes.
    async fn start_scheduler(&self, scx_name: &str, sched_mode: u32) -> Result<()>;
    /// Starts a scheduler with explicit command-line arguments.
    async fn start_scheduler_with_args(&self, scx_name: &str, scx_args: &[String]) -> Result<()>;
    /// Switches the running scheduler to another one using a preset mode.
    async fn switch_scheduler(&self, scx_name: &str, sched_mode: u32) -> Result<()>;
    /// Switches the running scheduler to another one with explicit arguments.
    async fn switch_scheduler_with_args(&self, scx_name: &str, scx_args: &[String]) -> Result<()>;
    /// Stops the running scheduler.
    async fn stop_scheduler(&self) -> Result<()>;
    /// Stops the running scheduler and starts it again with its original mode or arguments.
    async fn restart_scheduler(&self) -> Result<()>;
    /// Loads the default scheduler and mode from the loader's config file.
    async fn restore_default(&self) -> Result<()>;

    /// Lists the modes the loader has configured for a scheduler.
    async fn scheduler_modes(&self, scx_name: &str) -> Result<Vec<u32>>;
    /// Returns the arguments the loader uses for each mode of a scheduler.
    async fn scheduler_mode_args(&self, scx_name: &str) -> Result<Vec<(u32, Vec<String>)>>;

    /// Name of the scheduler that is currently running.
    #[zbus(property)]
    fn current_scheduler(&self) -> Result<String>;

    /// Mode of the running scheduler.
    #[zbus(property)]
    fn scheduler_mode(&self) -> Result<u32>;

    /// Arguments of the running scheduler; empty when it runs a preset mode.
    #[zbus(property)]
    fn current_scheduler_args(&self) -> Result<Vec<String>>;

    /// Schedulers the loader is able to run.
    #[zbus(property)]
    fn supported_schedulers(&self) -> Result<Vec<String>>;

    /// Default scheduler from the config file, or "unknown" when none is set.
    #[zbus(property)]
    fn default_scheduler(&self) -> Result<String>;

    /// Default mode from the config file.
    #[zbus(property)]
    fn default_mode(&self) -> Result<u32>;
}

/// One system-bus connection shared by every D-Bus call, instead of a new
/// connection (socket + auth handshake) per call.
static BUS: AsyncMutex<Option<Connection>> = AsyncMutex::const_new(None);

/// Returns the shared system-bus connection, connecting on first use.
async fn system_bus() -> Result<Connection> {
    let mut guard = BUS.lock().await;
    if let Some(conn) = guard.as_ref() {
        return Ok(conn.clone());
    }
    let conn = Connection::system().await?;
    *guard = Some(conn.clone());
    Ok(conn)
}

/// Forget the cached connection so the next call reconnects.
async fn reset_bus() {
    *BUS.lock().await = None;
}

/// Returns a proxy for the loader on the shared system-bus connection.
async fn loader_proxy() -> Result<ScxLoaderProxy<'static>> {
    let conn = system_bus().await?;
    ScxLoaderProxy::new(&conn).await
}

/// Watches the loader for changes and sends `msg` once per burst, reconnecting if it drops.
pub async fn run_listener<M, S>(mut output: S, msg: M)
where
    M: Clone,
    S: Sink<M> + Unpin,
{
    loop {
        // `Ok(false)` means the receiving side is gone: stop for good.
        if let Ok(false) = listen_once(&mut output, &msg).await {
            return;
        }
        // Bus unavailable or the property streams ended: reconnect and retry.
        reset_bus().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Runs one connect-and-watch session; `Ok(false)` means the receiver is gone.
async fn listen_once<M, S>(output: &mut S, msg: &M) -> Result<bool>
where
    M: Clone,
    S: Sink<M> + Unpin,
{
    let proxy = loader_proxy().await?;
    let mut sched_stream = proxy.receive_current_scheduler_changed().await;
    let mut mode_stream = proxy.receive_scheduler_mode_changed().await;
    let mut args_stream = proxy.receive_current_scheduler_args_changed().await;

    loop {
        tokio::select! {
            ev = sched_stream.next() => if ev.is_none() { return Ok(true); },
            ev = mode_stream.next() => if ev.is_none() { return Ok(true); },
            ev = args_stream.next() => if ev.is_none() { return Ok(true); },
        }

        // A scheduler switch emits both signals back to back. Wait briefly and
        // drain whatever piled up so it results in a single refresh.
        tokio::time::sleep(Duration::from_millis(100)).await;
        while sched_stream.next().now_or_never().flatten().is_some() {}
        while mode_stream.next().now_or_never().flatten().is_some() {}
        while args_stream.next().now_or_never().flatten().is_some() {}

        if output.send(msg.clone()).await.is_err() {
            return Ok(false);
        }
    }
}

/// Runs a command against the loader, with errors as plain strings.
pub async fn execute_cmd(cmd: BackendCmd) -> std::result::Result<(), String> {
    run_cmd(cmd).await.map_err(|e| e.to_string())
}

/// Maps each `BackendCmd` to its D-Bus call.
async fn run_cmd(cmd: BackendCmd) -> Result<()> {
    let proxy = loader_proxy().await?;

    match cmd {
        BackendCmd::Start { scheduler, mode } => {
            proxy.start_scheduler(&scheduler, mode as u32).await
        }
        BackendCmd::StartWithArgs { scheduler, args } => {
            proxy.start_scheduler_with_args(&scheduler, &args).await
        }
        BackendCmd::Switch { scheduler, mode } => {
            proxy.switch_scheduler(&scheduler, mode as u32).await
        }
        BackendCmd::SwitchWithArgs { scheduler, args } => {
            proxy.switch_scheduler_with_args(&scheduler, &args).await
        }
        BackendCmd::Stop => proxy.stop_scheduler().await,
        BackendCmd::Restart => proxy.restart_scheduler().await,
        BackendCmd::RestoreDefault => proxy.restore_default().await,
    }
}

/// Reads the loader and kernel state into a fresh snapshot.
pub async fn fetch_snapshot(inspected_sched: Option<&str>) -> AppSnapshot {
    let mut snap = AppSnapshot {
        kernel_status: read_kernel_status(),
        ..Default::default()
    };

    let proxy = match connect_loader().await {
        Ok(proxy) => proxy,
        Err(msg) => {
            snap.error_banner = Some(msg);
            return snap;
        }
    };

    if let Err(msg) = read_loader_state(&proxy, &mut snap).await {
        snap.error_banner = Some(msg);
        return snap;
    }

    read_extra_state(&proxy, &mut snap).await;

    // Inspect the scheduler picked in the UI, else the one that is running.
    let running_sched = snap.is_running().then(|| snap.current_scheduler.clone());
    let target = inspected_sched
        .filter(|s| !s.is_empty())
        .or(running_sched.as_deref());

    if let Some(target) = target {
        read_mode_info(&proxy, target, &mut snap).await;
    }

    snap
}

/// Connects to the loader, with a readable message for each way that can fail.
async fn connect_loader() -> std::result::Result<ScxLoaderProxy<'static>, String> {
    let conn = system_bus()
        .await
        .map_err(|_| "System D-Bus connection failed".to_string())?;
    ScxLoaderProxy::new(&conn)
        .await
        .map_err(|_| "Failed to bind org.scx.Loader proxy".to_string())
}

/// Fills in what is running and what the loader supports, or returns the error to show.
async fn read_loader_state(
    proxy: &ScxLoaderProxy<'_>,
    snap: &mut AppSnapshot,
) -> std::result::Result<(), String> {
    // The three property reads are independent, so issue them together.
    match tokio::join!(
        proxy.current_scheduler(),
        proxy.scheduler_mode(),
        proxy.supported_schedulers(),
    ) {
        (Ok(sched), Ok(mode), Ok(supported)) => {
            snap.connected = true;
            snap.current_scheduler = sched;
            snap.current_mode = SchedMode::from_u32(mode);
            snap.supported_schedulers = Arc::new(supported);
            Ok(())
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            Err(format!("scx_loader unavailable: {e}"))
        }
    }
}

/// Fills in the running scheduler's arguments and the configured default; older loaders lack these, so errors are ignored.
async fn read_extra_state(proxy: &ScxLoaderProxy<'_>, snap: &mut AppSnapshot) {
    let (args, default_sched, default_mode) = tokio::join!(
        proxy.current_scheduler_args(),
        proxy.default_scheduler(),
        proxy.default_mode(),
    );
    if let Ok(args) = args {
        snap.current_args = args;
    }
    if let Ok(sched) = default_sched {
        snap.default_scheduler = sched;
    }
    if let Ok(mode) = default_mode {
        snap.default_mode = SchedMode::from_u32(mode);
    }
}

/// Fills in the configured modes and per-mode arguments for one scheduler.
async fn read_mode_info(proxy: &ScxLoaderProxy<'_>, target: &str, snap: &mut AppSnapshot) {
    let (modes, args) = tokio::join!(
        proxy.scheduler_modes(target),
        proxy.scheduler_mode_args(target),
    );
    if let Ok(modes) = modes {
        snap.configured_modes = modes.into_iter().map(SchedMode::from_u32).collect();
    }
    if let Ok(args) = args {
        snap.mode_args = args
            .into_iter()
            .map(|(m, a)| (SchedMode::from_u32(m), a))
            .collect();
    }
}

/// Session-bus name and object path that identify the running app instance.
const GUI_NAME: &str = "org.scx.Gui";
const GUI_PATH: &str = "/org/scx/Gui";

/// D-Bus object that lets a second launch ask this instance to show its window.
struct GuiService {
    show: UnboundedSender<()>,
}

#[interface(name = "org.scx.Gui")]
impl GuiService {
    /// Asks the running instance to show its window.
    fn show_window(&self) {
        let _ = self.show.send(());
    }
}

/// Outcome of trying to become the only running instance.
pub enum Instance {
    /// This is the only copy; keep the connection alive to keep the name.
    Primary(zbus::blocking::Connection),
    /// Another copy is already running and has been asked to show its window.
    AlreadyRunning,
}

/// Claims the session-bus name, or asks the instance that owns it to show its window.
pub fn claim_instance(show: UnboundedSender<()>) -> Result<Instance> {
    // zbus allows replacing a name's owner by default; turn that off so a
    // second launch can never take the name from the first.
    let claimed = zbus::blocking::connection::Builder::session()?
        .name(GUI_NAME)?
        .allow_name_replacements(false)
        .replace_existing_names(false)
        .serve_at(GUI_PATH, GuiService { show })?
        .build();

    match claimed {
        Ok(conn) => Ok(Instance::Primary(conn)),
        Err(zbus::Error::NameTaken) => {
            let conn = zbus::blocking::Connection::session()?;
            conn.call_method(Some(GUI_NAME), GUI_PATH, Some(GUI_NAME), "ShowWindow", &())?;
            Ok(Instance::AlreadyRunning)
        }
        Err(e) => Err(e),
    }
}