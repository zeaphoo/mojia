//! End-to-end self test.
//!
//! Acts like a normal application: creates an IBus input context through
//! ibus-daemon, focuses it, sets capabilities/engine, and types "nihao".
//! The key path is client → ibus-daemon → mojia-ime-ibus. Signals are observed
//! with `gdbus monitor` because ibus sends forwarded signals with a non-unique
//! `sender` field, which zbus' strict header parser rejects.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

#[zbus::proxy(
    interface = "org.freedesktop.IBus",
    default_service = "org.freedesktop.IBus",
    default_path = "/org/freedesktop/IBus"
)]
trait IBus {
    fn create_input_context(
        &self,
        client_name: &str,
    ) -> zbus::Result<zbus::zvariant::OwnedObjectPath>;
    fn set_global_engine(&self, engine_name: &str) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.IBus.InputContext",
    default_service = "org.freedesktop.IBus",
    default_path = "/org/freedesktop/IBus"
)]
trait InputContext {
    fn focus_in(&self) -> zbus::Result<()>;
    fn focus_out(&self) -> zbus::Result<()>;
    fn set_capabilities(&self, caps: u32) -> zbus::Result<()>;
    fn set_engine(&self, engine_name: &str) -> zbus::Result<()>;
    fn process_key_event(&self, keyval: u32, keycode: u32, state: u32) -> zbus::Result<bool>;
    fn property_activate(&self, prop_name: &str, prop_state: u32) -> zbus::Result<()>;
}

/// `gdbus monitor` on the engine connection, collecting signal lines.
struct Monitor {
    child: Child,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Monitor {
    fn start(bus_address: &str) -> Result<Self> {
        let mut child = Command::new("gdbus")
            .args(["monitor", "--session", "--dest", mojia_ime_ibus::BUS_NAME])
            .env("DBUS_SESSION_BUS_ADDRESS", bus_address)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("spawning `gdbus monitor` (is glib installed?)")?;

        let stdout = child.stdout.take().context("gdbus monitor stdout")?;
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                sink.lock().unwrap().push(line);
            }
        });

        // Give the monitor time to subscribe before we type.
        std::thread::sleep(Duration::from_millis(500));
        Ok(Self { child, lines })
    }

    fn snapshot(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    /// Wait until a signal line contains both `member` and `needle`.
    fn wait_for(&self, member: &str, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self
                .snapshot()
                .iter()
                .any(|line| line.contains(member) && line.contains(needle))
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn run() -> Result<()> {
    let runtime = tokio::runtime::Runtime::new().context("creating tokio runtime")?;
    runtime.block_on(async_main())
}

async fn async_main() -> Result<()> {
    let bus_address = mojia_ime_ibus::bus::find_address()
        .context("finding the IBus bus (is ibus-daemon running?)")?;
    let connection = mojia_ime_ibus::bus::connect()
        .await
        .context("connecting to the IBus bus")?;

    let ibus = IBusProxy::new(&connection).await?;

    // The engine must have announced itself (`mojia-ime-ibus --register`) or be
    // installed in /usr/share/ibus/component before the daemon knows it.
    if let Err(err) = ibus.set_global_engine("mojia").await {
        bail!(
            "ibus-daemon does not know engine `mojia` ({err}).\n\
             Start the engine with `mojia-ime-ibus --register`, or install \
             data/mojia.xml into /usr/share/ibus/component and restart ibus."
        );
    }

    let path = ibus
        .create_input_context("mojia-selftest")
        .await
        .context("CreateInputContext")?;
    tracing::debug!(%path, "input context created");

    let context = InputContextProxy::builder(&connection)
        .path(path.clone())?
        .build()
        .await?;

    let monitor = Monitor::start(&bus_address)?;

    // Focus is an explicit capability in IBus; without it FocusIn is rejected.
    const CAPS: u32 = 0x1f; // PREEDIT | AUXILIARY | LOOKUP | FOCUS | PROPERTY
    context
        .set_capabilities(CAPS)
        .await
        .context("SetCapabilities")?;
    context.focus_in().await.context("FocusIn")?;
    if let Err(err) = context.set_engine("mojia").await {
        tracing::debug!(%err, "SetEngine failed (already using the global engine?)");
    }

    // The engine registers its InputMode property on focus/enable.
    if !monitor.wait_for("RegisterProperties", "'InputMode'", Duration::from_secs(5)) {
        bail!("engine did not register the InputMode property on focus");
    }
    // Let ibus-daemon finish wiring the freshly created engine object.
    tokio::time::sleep(Duration::from_millis(200)).await;

    // The very first input context after an engine (re)start can race with
    // ibus-daemon finishing the name/engine wiring; retry once if no preedit
    // made it through.
    let mut preedit_seen = false;
    for attempt in 0..2 {
        if attempt > 0 {
            context.process_key_event(0xff1b, 0, 0).await.ok(); // Escape
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        for ch in "nihao".chars() {
            let handled = context
                .process_key_event(ch as u32, 0, 0)
                .await
                .with_context(|| format!("ProcessKeyEvent({ch})"))?;
            if !handled {
                bail!("engine did not consume '{ch}'");
            }
        }
        if monitor.wait_for("UpdatePreeditText", "'ni hao'", Duration::from_secs(3)) {
            preedit_seen = true;
            break;
        }
    }
    if !preedit_seen {
        let seen = monitor.snapshot().join("\n");
        bail!("no UpdatePreeditText('ni hao') observed; monitor saw:\n{seen}");
    }
    if !monitor.wait_for("UpdateLookupTable", "'你好'", Duration::from_secs(3)) {
        let seen = monitor.snapshot().join("\n");
        bail!("no candidate 你好 observed; monitor saw:\n{seen}");
    }

    // ── Paging ────────────────────────────────────────────────────────
    // The panel pages by calling the engine's PageDown/PageUp, which arrive as
    // Page_Down/Page_Up key values; the table it receives must change.
    let before = monitor
        .snapshot()
        .into_iter()
        .filter(|line| line.contains("UpdateLookupTable"))
        .last()
        .unwrap_or_default();
    if !context.process_key_event(0xff56, 0, 0).await? {
        bail!("engine did not consume Page_Down");
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut after = before.clone();
    while Instant::now() < deadline {
        after = monitor
            .snapshot()
            .into_iter()
            .filter(|line| line.contains("UpdateLookupTable"))
            .last()
            .unwrap_or_default();
        if after != before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if after == before {
        bail!("Page_Down did not change the candidate table; panel saw:\n{before}");
    }
    // Back to the first page so the next step selects 你好.
    if !context.process_key_event(0xff55, 0, 0).await? {
        bail!("engine did not consume Page_Up");
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Space selects the first candidate.
    if !context.process_key_event(0x20, 0, 0).await? {
        bail!("engine did not consume space");
    }
    if !monitor.wait_for("CommitText", "'你好'", Duration::from_secs(3)) {
        let seen = monitor.snapshot().join("\n");
        bail!("no CommitText('你好') observed; monitor saw:\n{seen}");
    }

    // ── Shift toggles Chinese/ASCII mode ──────────────────────────────
    const RELEASE: u32 = 1 << 30;
    const SHIFT_L: u32 = 0xffe1;

    context.process_key_event(SHIFT_L, 0, 0).await?;
    context.process_key_event(SHIFT_L, 0, RELEASE).await?;
    if !monitor.wait_for("UpdateProperty", "'A'", Duration::from_secs(3)) {
        bail!("Shift did not switch to ASCII mode (no InputMode symbol 'A')");
    }
    // In ASCII mode the engine must not consume letters.
    if context.process_key_event(b'a' as u32, 0, 0).await? {
        bail!("engine consumed 'a' in ASCII mode");
    }

    // Shift back to Chinese mode: the symbol is 墨.
    context.process_key_event(SHIFT_L, 0, 0).await?;
    context.process_key_event(SHIFT_L, 0, RELEASE).await?;
    if !monitor.wait_for("UpdateProperty", "'墨'", Duration::from_secs(3)) {
        bail!("Shift did not switch back to Chinese mode");
    }
    if !context.process_key_event(b'n' as u32, 0, 0).await? {
        bail!("engine did not consume 'n' after switching back to Chinese");
    }
    context.process_key_event(0xff1b, 0, 0).await?; // Escape clears it

    // ── Mojia: a lone Shift switches mode, it does not commit ────────
    for ch in "nihao".chars() {
        if !context.process_key_event(ch as u32, 0, 0).await? {
            bail!("engine did not consume '{ch}' during the Shift test");
        }
    }
    let seen_before = monitor.snapshot().len();
    context.process_key_event(SHIFT_L, 0, 0).await?;
    context.process_key_event(SHIFT_L, 0, RELEASE).await?;
    if !monitor.wait_for("UpdateProperty", "'A'", Duration::from_secs(3)) {
        bail!("Shift did not switch to ASCII mode");
    }
    if monitor.snapshot()[seen_before..]
        .iter()
        .any(|line| line.contains("CommitText") && line.contains("nihao"))
    {
        bail!("Shift committed the raw code; it must only switch the mode");
    }
    // The composition is still there (inline ASCII); drop it and go back.
    context.process_key_event(0xff1b, 0, 0).await.ok(); // Escape
    context.process_key_event(SHIFT_L, 0, 0).await?;
    context.process_key_event(SHIFT_L, 0, RELEASE).await?;
    if !monitor.wait_for("UpdateProperty", "'墨'", Duration::from_secs(3)) {
        bail!("Shift did not switch back to Chinese mode");
    }

    // ── Full-width punctuation ────────────────────────────────────────
    if !context.process_key_event(b',' as u32, 0, 0).await? {
        bail!("engine did not consume ',' in Chinese mode");
    }
    if !monitor.wait_for("CommitText", "'，'", Duration::from_secs(3)) {
        let seen = monitor.snapshot().join("\n");
        bail!("full-width punctuation not committed; monitor saw:\n{seen}");
    }

    // Toggle full-width punctuation off: ',' must pass through.
    context.property_activate("mode.full_punct", 0).await?;
    if context.process_key_event(b',' as u32, 0, 0).await? {
        bail!("engine still consumed ',' after disabling full punctuation");
    }
    context.property_activate("mode.full_punct", 0).await?;

    // ── Nothing composes on its own ───────────────────────────────────
    // A digit or a symbol is the application's: the engine must not swallow
    // it. A capital letter does open the panel, with itself as candidate.
    for (keyval, what) in [
        (b'5' as u32, "a leading digit"),
        (b'@' as u32, "a leading symbol"),
        (b'/' as u32, "a leading symbol"),
    ] {
        if context.process_key_event(keyval, 0, 0).await? {
            bail!("{what} must be left to the application");
        }
    }
    let seen_before = monitor.snapshot().len();
    if !context.process_key_event(b'A' as u32, 0, 1).await? {
        bail!("a capital letter must open the candidate panel");
    }
    if !monitor.snapshot()[seen_before..]
        .iter()
        .any(|line| line.contains("UpdatePreeditText") && line.contains("'A'"))
    {
        let seen = monitor.snapshot()[seen_before..].join("\n");
        bail!("no preedit 'A' after a capital letter; monitor saw:\n{seen}");
    }
    if monitor.snapshot()[seen_before..]
        .iter()
        .any(|line| line.contains("CommitText"))
    {
        bail!("a capital letter must not commit anything by itself");
    }
    context.process_key_event(0xff1b, 0, 0).await.ok(); // Escape
    tokio::time::sleep(Duration::from_millis(100)).await;

    // ── No auto-fill: typing after a punctuation mark keeps composing ──
    let seen_before = monitor.snapshot().len();
    for ch in "nihao,".chars() {
        if !context.process_key_event(ch as u32, 0, 0).await? {
            bail!("engine did not consume '{ch}' before the punctuation check");
        }
    }
    if !context.process_key_event(b'a' as u32, 0, 0).await? {
        bail!("engine did not consume 'a' typed after ','");
    }
    if monitor.snapshot()[seen_before..]
        .iter()
        .any(|line| line.contains("CommitText"))
    {
        let seen = monitor.snapshot()[seen_before..].join("\n");
        bail!("typing after ',' committed the composition; monitor saw:\n{seen}");
    }
    context.process_key_event(0xff1b, 0, 0).await.ok(); // Escape

    // ── Two queued marks, then Backspace ─────────────────────────────
    // The second mark joins the composition, so the input holds a multi-byte
    // code point. Backspace used to count bytes, panic inside the D-Bus
    // method, and leave the caller waiting for a reply until it timed out
    // (the frontend froze for seconds). One character per Backspace now.
    for ch in "sp[[".chars() {
        if !context.process_key_event(ch as u32, 0, 0).await? {
            bail!("engine did not consume '{ch}' before the mark check");
        }
    }
    for step in 1..=2 {
        if !context.process_key_event(0xff08, 0, 0).await? {
            bail!("Backspace {step} after two queued marks must be consumed");
        }
    }
    context.process_key_event(0xff1b, 0, 0).await.ok(); // Escape
    tokio::time::sleep(Duration::from_millis(100)).await;

    // ── Full-width ASCII ─────────────────────────────────────────────
    context.property_activate("mode.full", 0).await?;
    context.process_key_event(SHIFT_L, 0, 0).await?;
    context.process_key_event(SHIFT_L, 0, RELEASE).await?;
    if !monitor.wait_for("UpdateProperty", "'A'", Duration::from_secs(3)) {
        bail!("Shift did not switch to ASCII mode");
    }
    if !context.process_key_event(b'a' as u32, 0, 0).await? {
        bail!("engine did not consume 'a' with full-width enabled");
    }
    if !monitor.wait_for("CommitText", "'ａ'", Duration::from_secs(3)) {
        let seen = monitor.snapshot().join("\n");
        bail!("full-width 'a' not committed; monitor saw:\n{seen}");
    }
    // Restore the default.
    context.property_activate("mode.full", 0).await?;

    context.focus_out().await.ok();
    drop(monitor);
    drop(context);

    println!("selftest OK");
    println!("  routed:     nihao through ibus-daemon");
    println!("  preedit:    ni hao (syllables separated)");
    println!("  candidates: include 你好");
    println!("  committed:  你好");
    println!("  shift:      InputMode 墨 ↔ A, no auto-commit");
    println!("  punct:      , → ， (mode.full_punct)");
    println!("  full width: a → ａ (mode.full)");
    Ok(())
}
