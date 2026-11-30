use anyhow::{Context, Result, bail};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Adb {
    pub executable: PathBuf,
    pub serial: String,
    pub name: String,
    transport_id: u64,
}

pub fn command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    // Keep ADB's local default so it can start a server on a fresh machine.
    // An explicit -H (even loopback) disables automatic server startup. Remove
    // environment overrides that could redirect commands to a remote server.
    command
        .args(["-P", "5037"])
        .env_remove("ADB_SERVER_SOCKET")
        .env_remove("ANDROID_ADB_SERVER_ADDRESS")
        .env_remove("ANDROID_ADB_SERVER_PORT");
    #[cfg(windows)]
    let command = {
        let mut command = command;
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW: no console per ADB command.
        command
    };
    command
}

/// ADB calls must not hang a reconnect on a half-removed USB device.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const RESTART_INTERVAL: Duration = Duration::from_secs(30);
const SERVER: &str = "127.0.0.1:5037";

fn output(mut command: Command) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            let _ = sender.send(bytes);
        });
        receiver
    }
    let (stdout, stderr) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "ADB did not respond in {} seconds",
                COMMAND_TIMEOUT.as_secs()
            );
        }
        thread::sleep(Duration::from_millis(20));
    };
    // The ADB server may inherit these pipes; do not wait for it to close them.
    let wait = Duration::from_secs(2);
    Ok(Output {
        status,
        stdout: stdout.recv_timeout(wait).unwrap_or_default(),
        stderr: stderr.recv_timeout(wait).unwrap_or_default(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    /// ADB's state word: "device" is ready, others need attention.
    pub state: String,
    pub model: Option<String>,
    pub usb: bool,
    transport_id: Option<u64>,
}

impl Device {
    pub fn ready(&self) -> bool {
        self.state == "device"
    }

    #[cfg(test)]
    pub fn for_test(serial: &str, state: &str) -> Self {
        Self {
            serial: serial.into(),
            state: state.into(),
            model: None,
            usb: true,
            transport_id: None,
        }
    }

    pub fn name(&self) -> String {
        match &self.model {
            Some(model) => format!("{model} ({})", self.serial),
            None => self.serial.clone(),
        }
    }

    pub fn hint(&self) -> &'static str {
        match self.state.as_str() {
            "device" => "ready",
            "unauthorized" => "accept the USB debugging prompt on the phone",
            "authorizing" => "waiting for authorization",
            "offline" => "offline: reconnect the cable",
            "no" => "no USB permission on this computer",
            _ => "not ready",
        }
    }
}

pub fn listing(executable: &Path) -> Result<String> {
    let mut command = command(executable);
    command.args(["devices", "-l"]);
    let output = output(command)
        .context("starting ADB; ensure the bundled ADB files and USB driver are present")?;
    if !output.status.success() {
        bail!("ADB failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_listing(listing: &str) -> Vec<Device> {
    listing
        .lines()
        .skip_while(|line| !line.starts_with("List of devices"))
        .skip(1)
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (serial, state) = (fields.next()?, fields.next()?);
            let field = |prefix: &str| {
                line.split_whitespace()
                    .find_map(|field| field.strip_prefix(prefix))
            };
            Some(Device {
                serial: serial.to_owned(),
                state: state.to_owned(),
                model: field("model:").map(|model| model.replace('_', " ")),
                usb: field("usb:").is_some(),
                transport_id: field("transport_id:").and_then(|id| id.parse().ok()),
            })
        })
        .collect()
}

/// Replace a running ADB server that is too old to report transport types.
/// Another program may start its own again, so this is rate limited.
fn restart_server(executable: &Path) -> Result<()> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|time| time.elapsed() < RESTART_INTERVAL) {
        bail!(
            "An older ADB server from another program is running and cannot verify USB devices. Close that program, then try again."
        );
    }
    *last = Some(Instant::now());
    log!("The running ADB server is too old to verify USB; restarting it with this ADB.");
    cycle_server(executable)
}

/// ADB on Windows can lose a reset USB device until its server starts afresh.
/// Does nothing while the server lists any device, so none is interrupted.
pub fn restart_if_no_devices(executable: &Path) -> Result<()> {
    if parse_listing(&listing(executable)?).is_empty() {
        log!("ADB lists no devices; restarting its server once.");
        cycle_server(executable)?;
    }
    Ok(())
}

fn cycle_server(executable: &Path) -> Result<()> {
    for action in ["kill-server", "start-server"] {
        let mut command = command(executable);
        command.arg(action);
        let output = output(command).with_context(|| format!("running adb {action}"))?;
        if !output.status.success() {
            bail!(
                "adb {action} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
    }
    Ok(())
}

/// A new server needs a moment to find phones and finish their handshakes.
fn settled_devices(executable: &Path) -> Result<Vec<Device>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let devices = parse_listing(&listing(executable)?);
        let settling = devices.is_empty()
            || devices
                .iter()
                .any(|device| matches!(device.state.as_str(), "authorizing" | "offline"));
        if !settling || Instant::now() >= deadline {
            return Ok(devices);
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// USB-connected devices only: wireless ADB and emulators are never offered.
pub fn usb_devices(executable: &Path) -> Result<Vec<Device>> {
    let mut devices = parse_listing(&listing(executable)?);
    if devices.iter().any(|device| !device.usb) {
        // Windows' native USB backend does not supply a bus path. Query the
        // actual transport type rather than guessing from the device serial.
        let snapshot = match transport_snapshot(SERVER)? {
            Some(snapshot) => snapshot,
            None => {
                restart_server(executable)?;
                // A new server assigns new transport IDs.
                devices = settled_devices(executable)?;
                transport_snapshot(SERVER)?.context(
                    "ADB cannot verify USB transport type; use the bundled Platform Tools",
                )?
            }
        };
        for device in devices.iter_mut().filter(|device| !device.usb) {
            device.usb = device
                .transport_id
                .is_some_and(|id| snapshot_has_usb_transport(&snapshot, id));
        }
    }
    devices.retain(|device| device.usb);
    Ok(devices)
}

fn choose(mut devices: Vec<Device>, requested: Option<&str>) -> Result<Device> {
    devices.retain(|device| requested.is_none_or(|wanted| wanted == device.serial));
    // An unready second phone must not get in the way of the only usable one.
    if devices.iter().any(Device::ready) {
        devices.retain(Device::ready);
    }
    let Some(device) = devices.first() else {
        bail!(
            "No matching Android device on USB. Connect it, enable USB debugging, and accept the prompt on the phone."
        );
    };
    if devices.len() != 1 {
        let names: Vec<_> = devices.iter().map(Device::name).collect();
        bail!(
            "Multiple USB devices found: {}. Choose one, or pass --device SERIAL.",
            names.join(", ")
        );
    }
    if !device.ready() {
        bail!("{}: {}", device.name(), device.hint());
    }
    Ok(device.clone())
}

pub fn select(executable: PathBuf, requested: Option<&str>) -> Result<Adb> {
    let device = choose(usb_devices(&executable)?, requested)?;
    Ok(Adb {
        executable,
        transport_id: device
            .transport_id
            .context("ADB did not report a transport ID; update Platform Tools")?,
        name: device.name(),
        serial: device.serial,
    })
}

/// Describe the phone's default network from `dumpsys connectivity`.
fn parse_network(dump: &str) -> Option<String> {
    let id = dump
        .lines()
        .find_map(|line| line.strip_prefix("Active default network: "))?
        .trim();
    let marker = format!("NetworkAgentInfo{{network{{{id}}}");
    let line = dump.lines().find(|line| line.contains(&marker))?;
    let info = line.split_once("ni{")?.1;
    let kind = info.split([' ', '[', '}']).next()?;
    Some(match kind {
        "WIFI" => "Wi-Fi".to_owned(),
        "MOBILE" => match info
            .split_once('[')
            .and_then(|(_, rest)| rest.split_once(']'))
        {
            Some((technology, _)) => format!("Mobile data ({technology})"),
            None => "Mobile data".to_owned(),
        },
        "VPN" => "VPN".to_owned(),
        "Ethernet" | "ETHERNET" => "Ethernet".to_owned(),
        other => other.to_owned(),
    })
}

impl Adb {
    pub fn cmd(&self) -> Command {
        let mut cmd = command(&self.executable);
        // Pin the transport so USB loss can never switch us to wireless ADB.
        cmd.args(["-t", &self.transport_id.to_string()]);
        cmd
    }

    pub fn run(&self, args: &[&str]) -> Result<String> {
        let mut command = self.cmd();
        command.args(args);
        let output = output(command).context("running ADB")?;
        if !output.status.success() {
            bail!(
                "ADB {} failed: {}",
                args.first().unwrap_or(&"command"),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    pub fn network(&self) -> Option<String> {
        parse_network(&self.run(&["shell", "dumpsys", "connectivity"]).ok()?)
    }
}

/// `None` means the server does not know the request: it predates it.
fn transport_snapshot(server: &str) -> Result<Option<String>> {
    let mut stream = TcpStream::connect_timeout(&server.parse()?, Duration::from_secs(3))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let service = "host:track-devices-proto-text";
    stream.write_all(format!("{:04x}{service}", service.len()).as_bytes())?;
    let mut status = [0; 4];
    stream.read_exact(&mut status)?;
    if &status == b"FAIL" {
        return Ok(None);
    }
    if &status != b"OKAY" {
        bail!("Unexpected reply from the ADB server");
    }
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = usize::from_str_radix(std::str::from_utf8(&length)?, 16)?;
    let mut snapshot = vec![0; length];
    stream.read_exact(&mut snapshot)?;
    Ok(Some(String::from_utf8(snapshot)?))
}

fn snapshot_has_usb_transport(snapshot: &str, transport_id: u64) -> bool {
    snapshot.split("device {").skip(1).any(|record| {
        let record = record.split('}').next().unwrap_or("");
        let fields: Vec<_> = record
            .lines()
            .filter_map(|line| line.trim().split_once(':'))
            .collect();
        fields
            .iter()
            .any(|(key, value)| *key == "connection_type" && value.trim() == "USB")
            && fields.iter().any(|(key, value)| {
                *key == "transport_id" && value.trim().parse::<u64>() == Ok(transport_id)
            })
    })
}

pub struct PhoneSession {
    pub adb: Adb,
    pub port: u16,
    remote_path: String,
    forward: Option<String>,
    child: Option<Child>,
}

impl PhoneSession {
    pub fn start(adb: Adb, runtime: &Path, token: &str) -> Result<Self> {
        let abi = adb.run(&["shell", "getprop", "ro.product.cpu.abi"])?;
        if !["arm64-v8a", "armeabi-v7a", "x86_64", "x86"].contains(&abi.as_str()) {
            bail!("Unsupported Android CPU ABI: {abi}");
        }
        let relay = runtime.join("relays").join(&abi).join("transbox-relay");
        if !relay.is_file() {
            bail!("No relay for {abi} in {}", relay.display());
        }
        // Names and token are generated hex; never interpolate user input into an Android shell.
        let remote_path = format!("/data/local/tmp/transbox-{}", &token[..16]);
        let mut session = Self {
            adb,
            port: 0,
            remote_path,
            forward: None,
            child: None,
        };
        log!("Starting Rust relay on Android ({abi})");
        session.adb.run(&[
            "push",
            relay.to_str().context("relay path must be UTF-8")?,
            &session.remote_path,
        ])?;
        session
            .adb
            .run(&["shell", "chmod", "700", &session.remote_path])?;
        let mut child = session
            .adb
            .cmd()
            .args(["shell", "-T", &session.remote_path, token])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("launching Android relay")?;
        if let Some(stderr) = child.stderr.take() {
            thread::spawn(move || {
                for line in BufReader::new(stderr)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    log!("Relay: {line}");
                }
            });
        }
        let stdout = child.stdout.take().context("relay stdout unavailable")?;
        session.child = Some(child);
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let result = reader.read_line(&mut line).map(|_| line);
            let _ = sender.send(result);
            // Keep draining until ADB closes stdout; do not break the remote process's pipe.
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        });
        let ready = receiver
            .recv_timeout(Duration::from_secs(12))
            .context("Android relay did not become ready in 12 seconds")??;
        let remote_port: u16 = ready
            .trim()
            .strip_prefix("TRANSBOX_READY ")
            .context("unexpected relay startup response")?
            .parse()
            .context("invalid relay port")?;
        let forward = session
            .adb
            .run(&["forward", "tcp:0", &format!("tcp:{remote_port}")])?;
        session.port = forward
            .parse()
            .context("ADB returned an invalid forwarding port")?;
        session.forward = Some(format!("tcp:{}", session.port));
        Ok(session)
    }
}

impl Drop for PhoneSession {
    fn drop(&mut self) {
        // Do not kill the ADB server: scrcpy or other tools may be using it.
        if let Some(forward) = &self.forward {
            let _ = self.adb.run(&["forward", "--remove", forward]);
        }
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        // If disconnected, the relay's heartbeat lease terminates it within 15 seconds.
        let _ = self.adb.run(&["shell", "rm", "-f", &self.remote_path]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emulators_wireless_and_unready_devices_do_not_block_the_only_usable_phone() {
        let listing = "* daemon started successfully\nList of devices attached\n\
            PHONE device usb:1-9 product:p model:moto_g86 device:d transport_id:1\n\
            OTHER unauthorized usb:1-2 transport_id:2\n\
            emulator-5554 device product:sdk model:sdk transport_id:3\n";
        let mut devices = parse_listing(listing);
        assert_eq!(devices.len(), 3);
        devices.retain(|device| device.usb);
        let chosen = choose(devices.clone(), None).unwrap();
        assert_eq!(chosen.serial, "PHONE");
        assert_eq!(chosen.name(), "moto g86 (PHONE)");
        let error = choose(devices.clone(), Some("OTHER")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("accept the USB debugging prompt")
        );
        assert!(choose(devices, Some("emulator-5554")).is_err());
    }

    #[test]
    fn detects_a_server_too_old_to_report_transports() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = thread::spawn(move || {
            for reply in ["FAIL0014unknown host service", "OKAY0003abc"] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 33];
                stream.read_exact(&mut request).unwrap();
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        assert_eq!(transport_snapshot(&address).unwrap(), None);
        assert_eq!(
            transport_snapshot(&address).unwrap().as_deref(),
            Some("abc")
        );
        server.join().unwrap();
    }

    #[test]
    fn reads_the_default_network() {
        let dump = "Active default network: 117\n\
          NetworkAgentInfo{network{102}  handle{1}  ni{MOBILE[LTE] CONNECTED extra: ims} x}\n\
          NetworkAgentInfo{network{117}  handle{2}  ni{WIFI CONNECTED extra: } x}\n";
        assert_eq!(parse_network(dump).as_deref(), Some("Wi-Fi"));
        let mobile = dump.replace("network: 117", "network: 102");
        assert_eq!(parse_network(&mobile).as_deref(), Some("Mobile data (LTE)"));
        assert_eq!(parse_network("Active default network: none"), None);
    }

    #[test]
    fn recognizes_usb_without_a_bus_path_but_never_socket_transport() {
        let snapshot = "device {\n serial: \"phone\"\n connection_type: USB\n transport_id: 7\n}\n\
                        device {\n serial: \"phone-over-wifi\"\n connection_type: SOCKET\n transport_id: 8\n}\n";
        assert!(snapshot_has_usb_transport(snapshot, 7));
        assert!(!snapshot_has_usb_transport(snapshot, 8));
        assert!(!snapshot_has_usb_transport(snapshot, 9));
    }
}
