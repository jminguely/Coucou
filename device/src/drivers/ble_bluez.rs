//! Real Raspberry Pi 3B BlueZ BLE GATT Peripheral over pure-Rust D-Bus (`zbus`).
//!
//! Exposes the Coucou Onboarding GATT Service (`C0C00001-...`), RX write (`C0C00002-...`),
//! and TX notify (`C0C00003-...`) characteristics matching `OnboardingTransport.swift` bit-for-bit.
//!
//! Security invariants (Zero-QR v2):
//! - Only active during `BleOnboarding` (triggered by 5 s Red+Green physical hold, 180 s max).
//! - Handshake derives an ephemeral X25519 encrypted session + 2-color visual SAS (`6 + 6` LEDs).
//! - No privileged command (`ScanWifi`, `ConfigureWifi`, `EnrollAdmin`) is accepted until the
//!   physical Green button is pressed on the box (`confirm_pairing()`).
//! - If the box already has an Admin, `EnrollAdmin` is strictly rejected (Wi-Fi changes only).
//! - 5 rejected/failed handshakes trigger a 60 s lockout.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex};
#[cfg(target_os = "linux")]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use coucou_core::ble::SasColor;
#[cfg(target_os = "linux")]
use coucou_core::{
    ble::{
        BLE_CONFIRM_TIMEOUT_SECS, BleCommand, BleHandshakeGate, BleResponse, BleSession,
    },
    crypto::{DeviceIdentity, DeviceKind},
    protocol::{ContactColor, PeerRole},
    storage::CoucouStore,
};
#[cfg(target_os = "linux")]
use tokio::sync::mpsc;
#[cfg(target_os = "linux")]
use zbus::{
    Connection,
    fdo::ObjectManager,
    interface,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

#[cfg(target_os = "linux")]
use super::{
    ble_framing::{
        BlePacketReassembler, COUCOU_BLE_RX_CHAR_UUID, COUCOU_BLE_SERVICE_UUID,
        COUCOU_BLE_TX_CHAR_UUID, chunk_ble_packet,
    },
    wifi_nmcli::{
        connect_wifi_linux, current_wifi_ssid_linux, is_wifi_online_linux, scan_wifi_24ghz_linux,
    },
};

#[cfg(target_os = "linux")]
const BLE_APP_ROOT: &str = "/ch/helvet/coucou/ble";
#[cfg(target_os = "linux")]
const BLE_SERVICE_PATH: &str = "/ch/helvet/coucou/ble/service0";
#[cfg(target_os = "linux")]
const BLE_RX_CHAR_PATH: &str = "/ch/helvet/coucou/ble/service0/char_rx";
#[cfg(target_os = "linux")]
const BLE_TX_CHAR_PATH: &str = "/ch/helvet/coucou/ble/service0/char_tx";
#[cfg(target_os = "linux")]
const BLE_ADV_PATH: &str = "/ch/helvet/coucou/adv0";
#[cfg(target_os = "linux")]
const BLUEZ_ADAPTER_PATH: &str = "/org/bluez/hci0";

/// Events emitted by the BlueZ BLE GATT server back into the Pi hardware loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlePeripheralEvent {
    PairingRequested { left: SasColor, right: SasColor },
    AdminEnrolled { admin_name: String, box_name: String },
    SetupFinished,
}

/// Control commands sent from the hardware loop / `LinuxBluezBle` to the async D-Bus task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BleControlCmd {
    StartAdvertising,
    StopAdvertising,
    ConfirmPairing,
    RejectPairing,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Eq)]
enum BleConfirmState {
    None,
    Pending { deadline: std::time::Instant },
    Accepted,
    Rejected { reason: String },
}

#[cfg(target_os = "linux")]
struct BleSessionState {
    identity: DeviceIdentity,
    store: Arc<Mutex<CoucouStore>>,
    iroh_addr_provider: Arc<dyn Fn() -> String + Send + Sync>,
    gate: BleHandshakeGate,
    session: Option<BleSession>,
    confirm_state: BleConfirmState,
    reassembler: BlePacketReassembler,
    event_tx: mpsc::UnboundedSender<BlePeripheralEvent>,
}

#[cfg(target_os = "linux")]
impl BleSessionState {
    fn reset_session(&mut self) {
        self.session = None;
        self.confirm_state = BleConfirmState::None;
        self.reassembler.reset();
    }

    fn handle_packet(&mut self, packet: &[u8]) -> Vec<u8> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(1_700_000_000);

        if self.session.is_none() {
            let (box_name, has_existing_admin) = self
                .store
                .lock()
                .ok()
                .map(|st| {
                    let name = st
                        .get_settings()
                        .map(|s| s.box_name)
                        .unwrap_or_else(|_| "Ma boîte Coucou".to_string());
                    let admin = st.has_any_admin().unwrap_or(false);
                    (name, admin)
                })
                .unwrap_or_else(|| ("Ma boîte Coucou".to_string(), false));

            return match self
                .gate
                .accept_hello(packet, &box_name, has_existing_admin, now)
            {
                Ok((reply_bytes, sess, sas)) => {
                    println!(
                        "  [BLE] Handshake challenge sent (SAS={} — awaiting Green button press)",
                        sas.french_label()
                    );
                    self.session = Some(sess);
                    self.confirm_state = BleConfirmState::Pending {
                        deadline: std::time::Instant::now()
                            + Duration::from_secs(BLE_CONFIRM_TIMEOUT_SECS as u64),
                    };
                    let _ = self.event_tx.send(BlePeripheralEvent::PairingRequested {
                        left: sas.left,
                        right: sas.right,
                    });
                    reply_bytes
                }
                Err(e) => {
                    eprintln!("  [BLE] Handshake rejected: {e}");
                    BleHandshakeGate::encode_error_reply(&e)
                }
            };
        }

        let Some(sess) = self.session.as_mut() else {
            return vec![0x01];
        };
        let cmd: BleCommand = match sess.decrypt_payload(packet) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("  [BLE] Decrypt error: {e}");
                self.reset_session();
                return vec![0x01];
            }
        };

        // Sync physical Green button confirmation into BleSession before gating commands
        if matches!(self.confirm_state, BleConfirmState::Accepted) {
            sess.mark_confirmed();
        }

        let mut drop_session_after = false;
        let response = if let Err(unauth) = sess.ensure_confirmed_for(&cmd) {
            BleResponse::Error(unauth.to_string())
        } else {
            match cmd {
                BleCommand::CheckConfirmation => match &self.confirm_state {
                    BleConfirmState::Accepted => {
                        sess.mark_confirmed();
                        BleResponse::ConfirmationAccepted
                    }
                    BleConfirmState::Pending { deadline } => {
                        if std::time::Instant::now() > *deadline {
                            self.gate.record_failure(now);
                            self.confirm_state = BleConfirmState::Rejected {
                                reason: "Temps écoulé (30 s) — appuyez sur le bouton Vert de la boîte.".into(),
                            };
                            drop_session_after = true;
                            BleResponse::ConfirmationRejected {
                                reason: "Temps écoulé (30 s) — appuyez sur le bouton Vert de la boîte.".into(),
                            }
                        } else {
                            BleResponse::ConfirmationPending
                        }
                    }
                    BleConfirmState::Rejected { reason } => {
                        drop_session_after = true;
                        BleResponse::ConfirmationRejected {
                            reason: reason.clone(),
                        }
                    }
                    BleConfirmState::None => {
                        drop_session_after = true;
                        BleResponse::ConfirmationRejected {
                            reason: "Session expirée.".into(),
                        }
                    }
                },
                BleCommand::ScanWifi => {
                    println!("  [BLE] Scanning 2.4 GHz Wi-Fi networks...");
                    let current_ssid = current_wifi_ssid_linux();
                    let is_online = is_wifi_online_linux();
                    let nets = scan_wifi_24ghz_linux();
                    println!(
                        "  [BLE] Wi-Fi status: current={current_ssid:?}, online={is_online}, found {} 2.4 GHz network(s)",
                        nets.len()
                    );
                    BleResponse::WifiList {
                        current_ssid,
                        is_online,
                        networks: nets,
                    }
                }
                BleCommand::ConfigureWifi { ssid, passphrase } => {
                    println!("  [BLE] Configuring Wi-Fi SSID '{ssid}'...");
                    match connect_wifi_linux(&ssid, &passphrase) {
                        Ok(()) => {
                            println!("  [BLE] Wi-Fi connected to '{ssid}' — waiting 1.5s for DHCP/iroh route...");
                            std::thread::sleep(Duration::from_millis(1500));
                            BleResponse::WifiConnected { ssid }
                        }
                        Err(reason) => {
                            eprintln!("  [BLE] Wi-Fi connect failed: {reason}");
                            BleResponse::WifiError { reason }
                        }
                    }
                }
                BleCommand::EnrollAdmin {
                    admin_card,
                    box_name,
                } => {
                    if let Err(e) = admin_card.verify() {
                        BleResponse::Error(format!("invalid admin card: {e}"))
                    } else if let Ok(st) = self.store.lock() {
                        // SECURITY INVARIANT: once an Admin owns the box, BLE mode ONLY allows
                        // Wi-Fi reconfiguration — never hijacking or adding a new Admin!
                        if st.has_any_admin().unwrap_or(false) {
                            BleResponse::Error(
                                "Cette boîte appartient déjà à un parent. Seul le Wi-Fi peut être modifié."
                                    .into(),
                            )
                        } else {
                            let clean_name = if box_name.trim().is_empty() {
                                "Ma boîte Coucou".to_string()
                            } else {
                                box_name.trim().to_string()
                            };
                            let mut settings = st.get_settings().unwrap_or_default();
                            settings.box_name = clean_name.clone();
                            let _ = st.save_settings(&settings);
                            match st.upsert_peer(&admin_card, PeerRole::Admin, ContactColor::Ciel, now) {
                                Ok(()) => {
                                    let box_card = self
                                        .identity
                                        .signed_card(clean_name.clone(), DeviceKind::Box);
                                    let box_iroh_addr_json = (self.iroh_addr_provider)();
                                    println!(
                                        "  [BLE] Enrolled Admin '{}' for box '{}'",
                                        admin_card.display_name, clean_name
                                    );
                                    let _ = self.event_tx.send(BlePeripheralEvent::AdminEnrolled {
                                        admin_name: admin_card.display_name,
                                        box_name: clean_name,
                                    });
                                    BleResponse::AdminEnrolled {
                                        box_card,
                                        box_iroh_addr_json,
                                    }
                                }
                                Err(e) => BleResponse::Error(format!("store peer failed: {e}")),
                            }
                        }
                    } else {
                        BleResponse::Error("store mutex poisoned".into())
                    }
                }
                BleCommand::FinishSetup => {
                    println!("  [BLE] Setup finished — closing BLE onboarding");
                    let _ = self.event_tx.send(BlePeripheralEvent::SetupFinished);
                    drop_session_after = true;
                    BleResponse::SetupFinished
                }
            }
        };

        let encrypted = sess.encrypt_payload(&response).unwrap_or_else(|_| vec![0x01]);
        if drop_session_after {
            self.reset_session();
        }
        encrypted
    }
}

#[cfg(target_os = "linux")]
struct GattServiceInterface;

#[cfg(target_os = "linux")]
#[interface(name = "org.bluez.GattService1")]
impl GattServiceInterface {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        COUCOU_BLE_SERVICE_UUID.to_string()
    }

    #[zbus(property)]
    fn primary(&self) -> bool {
        true
    }
}

#[cfg(target_os = "linux")]
struct GattTxCharInterface {
    state: Arc<Mutex<BleSessionState>>,
    value: Arc<Mutex<Vec<u8>>>,
    notifying: Arc<Mutex<bool>>,
}

#[cfg(target_os = "linux")]
#[interface(name = "org.bluez.GattCharacteristic1")]
impl GattTxCharInterface {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        COUCOU_BLE_TX_CHAR_UUID.to_string()
    }

    #[zbus(property)]
    fn service(&self) -> OwnedObjectPath {
        ObjectPath::from_static_str_unchecked(BLE_SERVICE_PATH).into()
    }

    #[zbus(property)]
    fn flags(&self) -> Vec<String> {
        vec!["notify".to_string(), "read".to_string()]
    }

    #[zbus(property)]
    fn notifying(&self) -> bool {
        self.notifying.lock().map(|g| *g).unwrap_or(false)
    }

    #[zbus(property)]
    fn value(&self) -> Vec<u8> {
        self.value.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn read_value(&self, _options: HashMap<String, OwnedValue>) -> Vec<u8> {
        self.value.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn start_notify(&self) {
        if let Ok(mut g) = self.notifying.lock() {
            *g = true;
        }
        if let Ok(mut st) = self.state.lock() {
            st.reset_session();
        }
    }

    fn stop_notify(&self) {
        if let Ok(mut g) = self.notifying.lock() {
            *g = false;
        }
        if let Ok(mut st) = self.state.lock() {
            st.reset_session();
        }
    }
}

#[cfg(target_os = "linux")]
struct GattRxCharInterface {
    state: Arc<Mutex<BleSessionState>>,
    tx_value: Arc<Mutex<Vec<u8>>>,
    conn: Connection,
}

#[cfg(target_os = "linux")]
#[interface(name = "org.bluez.GattCharacteristic1")]
impl GattRxCharInterface {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        COUCOU_BLE_RX_CHAR_UUID.to_string()
    }

    #[zbus(property)]
    fn service(&self) -> OwnedObjectPath {
        ObjectPath::from_static_str_unchecked(BLE_SERVICE_PATH).into()
    }

    #[zbus(property)]
    fn flags(&self) -> Vec<String> {
        vec!["write".to_string(), "write-without-response".to_string()]
    }

    async fn write_value(&self, value: Vec<u8>, _options: HashMap<String, OwnedValue>) {
        let maybe_packet = {
            let Ok(mut st) = self.state.lock() else {
                return;
            };
            match st.reassembler.push_chunk(&value) {
                Ok(pkt) => pkt,
                Err(e) => {
                    eprintln!("  [BLE] Framing error: {e}");
                    st.reassembler.reset();
                    None
                }
            }
        };

        let Some(packet) = maybe_packet else {
            return;
        };

        let state_arc = Arc::clone(&self.state);
        let tx_value_arc = Arc::clone(&self.tx_value);
        let conn_clone = self.conn.clone();
        tokio::spawn(async move {
            let reply = match tokio::task::spawn_blocking(move || {
                let Ok(mut st) = state_arc.lock() else {
                    return vec![0x01];
                };
                st.handle_packet(&packet)
            })
            .await
            {
                Ok(r) => r,
                Err(_) => vec![0x01],
            };

            let Ok(chunks) = chunk_ble_packet(&reply, 20) else {
                return;
            };

            let Ok(tx_ref) = conn_clone
                .object_server()
                .interface::<_, GattTxCharInterface>(BLE_TX_CHAR_PATH)
                .await
            else {
                return;
            };

            for chunk in chunks {
                if let Ok(mut v) = tx_value_arc.lock() {
                    *v = chunk;
                }
                let emitter: SignalEmitter<'_> = tx_ref.signal_emitter().clone();
                let _ = tx_ref.get().await.value_changed(&emitter).await;
                tokio::time::sleep(Duration::from_millis(18)).await;
            }
        });
    }
}

#[cfg(target_os = "linux")]
struct LeAdvertisementInterface;

#[cfg(target_os = "linux")]
#[interface(name = "org.bluez.LEAdvertisement1")]
impl LeAdvertisementInterface {
    #[zbus(property, name = "Type")]
    fn adv_type(&self) -> String {
        "peripheral".to_string()
    }

    /// Strict BLE 4.1 31-byte legacy PDU budget on Pi 3B (BCM43438):
    /// Flags (3 B) + 128-bit Service UUID (18 B) = 21 B <= 31 B!
    /// (`Adapter1.Alias` supplies `Coucou-XXXX` in the separate Scan Response packet.)
    #[zbus(property, name = "ServiceUUIDs")]
    fn service_uuids(&self) -> Vec<String> {
        vec![COUCOU_BLE_SERVICE_UUID.to_string()]
    }

    fn release(&self) {}
}

/// Real Linux `BleHal` implementation backed by BlueZ D-Bus GATT & LE Advertising.
#[cfg(target_os = "linux")]
pub struct LinuxBluezBle {
    advertising: bool,
    ctrl_tx: mpsc::UnboundedSender<BleControlCmd>,
}

#[cfg(target_os = "linux")]
impl LinuxBluezBle {
    pub fn spawn(
        ble_name: String,
        identity: DeviceIdentity,
        store: Arc<Mutex<CoucouStore>>,
        iroh_addr_provider: Arc<dyn Fn() -> String + Send + Sync>,
    ) -> (
        Self,
        mpsc::UnboundedSender<BleControlCmd>,
        mpsc::UnboundedReceiver<BlePeripheralEvent>,
    ) {
        let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::unbounded_channel();

        let state = Arc::new(Mutex::new(BleSessionState {
            gate: BleHandshakeGate::new(&identity),
            identity,
            store,
            iroh_addr_provider,
            session: None,
            confirm_state: BleConfirmState::None,
            reassembler: BlePacketReassembler::default(),
            event_tx,
        }));

        tokio::spawn(async move {
            run_bluez_controller(ble_name, state, ctrl_rx).await;
        });

        let ctrl_tx_ext = ctrl_tx.clone();
        (
            Self {
                advertising: false,
                ctrl_tx,
            },
            ctrl_tx_ext,
            event_rx,
        )
    }
}

#[cfg(target_os = "linux")]
impl crate::hal::BleHal for LinuxBluezBle {
    fn start_advertising(&mut self, _timeout_secs: u64) {
        self.advertising = true;
        let _ = self.ctrl_tx.send(BleControlCmd::StartAdvertising);
    }

    fn stop_advertising(&mut self) {
        self.advertising = false;
        let _ = self.ctrl_tx.send(BleControlCmd::StopAdvertising);
    }

    fn is_advertising(&self) -> bool {
        self.advertising
    }
}

#[cfg(target_os = "linux")]
async fn run_bluez_controller(
    ble_name: String,
    state: Arc<Mutex<BleSessionState>>,
    mut ctrl_rx: mpsc::UnboundedReceiver<BleControlCmd>,
) {
    let conn = match Connection::system().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("coucou-ble: system D-Bus unavailable ({e}) — BLE onboarding disabled");
            return;
        }
    };

    let tx_value = Arc::new(Mutex::new(Vec::<u8>::new()));
    let tx_notifying = Arc::new(Mutex::new(false));

    let server = conn.object_server();
    if let Err(e) = server.at(BLE_APP_ROOT, ObjectManager).await {
        eprintln!("coucou-ble: ObjectManager export failed: {e}");
        return;
    }
    if let Err(e) = server.at(BLE_SERVICE_PATH, GattServiceInterface).await {
        eprintln!("coucou-ble: GattService export failed: {e}");
        return;
    }
    if let Err(e) = server
        .at(
            BLE_TX_CHAR_PATH,
            GattTxCharInterface {
                state: Arc::clone(&state),
                value: Arc::clone(&tx_value),
                notifying: Arc::clone(&tx_notifying),
            },
        )
        .await
    {
        eprintln!("coucou-ble: TX characteristic export failed: {e}");
        return;
    }
    if let Err(e) = server
        .at(
            BLE_RX_CHAR_PATH,
            GattRxCharInterface {
                state: Arc::clone(&state),
                tx_value: Arc::clone(&tx_value),
                conn: conn.clone(),
            },
        )
        .await
    {
        eprintln!("coucou-ble: RX characteristic export failed: {e}");
        return;
    }
    if let Err(e) = server.at(BLE_ADV_PATH, LeAdvertisementInterface).await {
        eprintln!("coucou-ble: LEAdvertisement export failed: {e}");
        return;
    }

    let mut is_registered = false;
    while let Some(cmd) = ctrl_rx.recv().await {
        match cmd {
            BleControlCmd::StartAdvertising => {
                if is_registered {
                    continue;
                }
                if let Ok(mut st) = state.lock() {
                    st.reset_session();
                }
                let mut last_err = None;
                for attempt in 1..=8 {
                    match start_bluez_ble(&conn, &ble_name).await {
                        Ok(adapter) => {
                            is_registered = true;
                            last_err = None;
                            println!(
                                "coucou-ble: BlueZ GATT peripheral ADVERTISING on {adapter} as '{ble_name}'"
                            );
                            break;
                        }
                        Err(e) => {
                            last_err = Some(e);
                            if attempt < 8 {
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                        }
                    }
                }
                if let Some(e) = last_err {
                    eprintln!("coucou-ble: failed to start BLE advertising after 8 attempts ({e})");
                }
            }
            BleControlCmd::StopAdvertising => {
                if !is_registered {
                    continue;
                }
                if let Ok(mut st) = state.lock() {
                    st.reset_session();
                }
                stop_bluez_ble(&conn).await;
                is_registered = false;
                println!("coucou-ble: BlueZ GATT peripheral STOPPED");
            }
            BleControlCmd::ConfirmPairing => {
                if let Ok(mut st) = state.lock() {
                    st.confirm_state = BleConfirmState::Accepted;
                    st.gate.reset_failures();
                    if let Some(sess) = st.session.as_mut() {
                        sess.mark_confirmed();
                    }
                    println!("  [BLE] Physical Green button pressed -> BLE session CONFIRMED!");
                }
            }
            BleControlCmd::RejectPairing => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(1_700_000_000);
                if let Ok(mut st) = state.lock() {
                    st.gate.record_failure(now);
                    st.confirm_state = BleConfirmState::Rejected {
                        reason: "Appairage refusé sur la boîte Coucou.".into(),
                    };
                    println!("  [BLE] Physical rejection / timeout -> BLE session REJECTED");
                }
            }
        }
    }

    if is_registered {
        stop_bluez_ble(&conn).await;
    }
}

#[cfg(target_os = "linux")]
async fn find_bluez_adapter(conn: &Connection) -> Result<String, zbus::Error> {
    let reply = conn
        .call_method(
            Some("org.bluez"),
            "/",
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .await?;
    let objects: HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>> =
        reply.body().deserialize()?;
    for (path, ifaces) in objects {
        if ifaces.contains_key("org.bluez.GattManager1")
            && ifaces.contains_key("org.bluez.LEAdvertisingManager1")
        {
            return Ok(path.as_str().to_string());
        }
    }
    Ok(BLUEZ_ADAPTER_PATH.to_string())
}

#[cfg(target_os = "linux")]
async fn start_bluez_ble(conn: &Connection, ble_name: &str) -> Result<String, zbus::Error> {
    let adapter = find_bluez_adapter(conn).await?;

    // 1. Power on BCM43438 adapter & set human-friendly Scan Response alias (`Coucou-XXXX`)
    if let Err(e) = conn
        .call_method(
            Some("org.bluez"),
            adapter.as_str(),
            Some("org.freedesktop.DBus.Properties"),
            "Set",
            &("org.bluez.Adapter1", "Powered", Value::Bool(true)),
        )
        .await
    {
        eprintln!("coucou-ble: warning setting Adapter1.Powered=true on {adapter}: {e}");
    } else {
        // Give BCM43438 HCI power-up time to settle before registering LE advertisement
        tokio::time::sleep(Duration::from_millis(400)).await;
    }

    if let Err(e) = conn
        .call_method(
            Some("org.bluez"),
            adapter.as_str(),
            Some("org.freedesktop.DBus.Properties"),
            "Set",
            &("org.bluez.Adapter1", "Alias", Value::from(ble_name)),
        )
        .await
    {
        eprintln!("coucou-ble: warning setting Adapter1.Alias on {adapter}: {e}");
    }

    // 2. Register GATT Application (tolerate AlreadyExists from a previous partial attempt)
    let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let app_path = ObjectPath::from_static_str_unchecked(BLE_APP_ROOT);
    if let Err(e) = conn
        .call_method(
            Some("org.bluez"),
            adapter.as_str(),
            Some("org.bluez.GattManager1"),
            "RegisterApplication",
            &(app_path, &empty_opts),
        )
        .await
        && !e.to_string().contains("AlreadyExists")
    {
        return Err(e);
    }

    // 3. Register LE Peripheral Advertisement (clean any stale registration first)
    let adv_path = ObjectPath::from_static_str_unchecked(BLE_ADV_PATH);
    let _ = conn
        .call_method(
            Some("org.bluez"),
            adapter.as_str(),
            Some("org.bluez.LEAdvertisingManager1"),
            "UnregisterAdvertisement",
            &(adv_path.clone(),),
        )
        .await;
    conn.call_method(
        Some("org.bluez"),
        adapter.as_str(),
        Some("org.bluez.LEAdvertisingManager1"),
        "RegisterAdvertisement",
        &(adv_path, &empty_opts),
    )
    .await?;
    Ok(adapter)
}

#[cfg(target_os = "linux")]
async fn stop_bluez_ble(conn: &Connection) {
    let adv_path = ObjectPath::from_static_str_unchecked(BLE_ADV_PATH);
    let _ = conn
        .call_method(
            Some("org.bluez"),
            BLUEZ_ADAPTER_PATH,
            Some("org.bluez.LEAdvertisingManager1"),
            "UnregisterAdvertisement",
            &(adv_path,),
        )
        .await;

    let app_path = ObjectPath::from_static_str_unchecked(BLE_APP_ROOT);
    let _ = conn
        .call_method(
            Some("org.bluez"),
            BLUEZ_ADAPTER_PATH,
            Some("org.bluez.GattManager1"),
            "UnregisterApplication",
            &(app_path,),
        )
        .await;
}
