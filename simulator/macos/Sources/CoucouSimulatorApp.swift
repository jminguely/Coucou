import AppKit
import SwiftUI

/// Multi-box macOS SwiftUI hardware simulator (`CoucouSimulator.app`).
///
/// Drives the **real Rust `coucou-device` state machine + `iroh` P2P + encrypted BLE GATT
/// loopback + SQLite WAL** via UniFFI (`CoucouFFI.xcframework`), and exposes a live
/// localhost Simulator bridge so **`CoucouIOS` (iOS Simulator)** can enroll itself,
/// preview LED colors live, pair its own NFC photo card, and exchange real voice messages!
@main
struct CoucouSimulatorApp: App {
    var body: some Scene {
        WindowGroup("Coucou Box Simulator") {
            LiveSimulatorWorkspaceView()
                .frame(minWidth: 920, minHeight: 600)
        }
    }
}

@MainActor
final class LiveSimulatorStore: ObservableObject {
    @Published var snapshot: FfiBoxSnapshot?
    @Published var companionPeers: [FfiPeerSummary] = []
    @Published var companionMessages: [FfiMessageSummary] = []
    @Published var statusBanner: String?
    @Published var isHoldingRed = false
    @Published var activeCardUid: String?

    private var box: CoucouBoxSimulator?
    private var companion: CoucouCompanionClient?
    private let audio = MacAudioEngine()
    private var redPressedAt: Date?
    private var tickTimer: Timer?

    init() {
        bootEngines()
    }

    func bootEngines() {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("CoucouSimWorkspace-\(UUID().uuidString.prefix(6))")
        let boxDir = root.appendingPathComponent("box-leo").path
        let phoneDir = root.appendingPathComponent("phone-maman").path

        do {
            let simBox = try CoucouBoxSimulator(
                dataDir: boxDir,
                hardwareSerial: "macbook-sim-leo-01",
                boxName: "Boîte de Léo",
                localOnly: true
            )
            _ = try simBox.startBleLoopbackServer(port: 0)
            _ = try simBox.startSimHttpBridge(preferredPort: 19420)
            let simPhone = try CoucouCompanionClient(
                dataDir: phoneDir,
                displayName: "Maman",
                localOnly: true
            )
            self.box = simBox
            self.companion = simPhone
            refresh()

            tickTimer?.invalidate()
            tickTimer = Timer.scheduledTimer(withTimeInterval: 0.033, repeats: true) { [weak self] _ in
                Task { @MainActor in
                    self?.tickFrame()
                }
            }
        } catch {
            statusBanner = "Erreur d'initialisation Rust : \(error.localizedDescription)"
        }
    }

    func refresh() {
        guard let box else { return }
        do {
            let clips = try box.drainPendingAudio()
            if !clips.isEmpty {
                audio.playClips(clips)
            }
            let snap = try box.snapshot()
            self.snapshot = snap
            if let companion {
                self.companionPeers = try companion.listPeers()
                self.companionMessages = try companion.listMessages(peerNodeIdHex: snap.nodeIdHex)
            }
        } catch {
            statusBanner = error.localizedDescription
        }
    }

    private func tickFrame() {
        guard let box else { return }
        try? box.tick(advanceMs: 33)
        refresh()
    }

    // MARK: - Box Physical Controls

    func toggleRedTalk() {
        guard let box else { return }
        do {
            if !isHoldingRed {
                try box.pressRed()
                let snap = try box.snapshot()
                if snap.isRecording {
                    isHoldingRed = true
                    redPressedAt = Date()
                    audio.startCapture()
                }
            } else {
                let pcm = audio.stopCapture()
                let elapsed = UInt64(max(900, Date().timeIntervalSince(redPressedAt ?? Date()) * 1000))
                isHoldingRed = false
                let enqueued = try box.releaseRed(recordedPcmI16: pcm, heldMs: elapsed)
                if enqueued, let companion, snapshot?.wifiOnline == true {
                    _ = try? box.flushOutboxTo(
                        peerIrohAddrJson: companion.irohAddrJson(),
                        peerNodeIdHex: companion.nodeIdHex()
                    )
                }
            }
            refresh()
        } catch {
            statusBanner = error.localizedDescription
        }
    }

    func pressGreenListen() {
        guard let box else { return }
        do {
            if let playback = try box.pressGreen() {
                statusBanner = "Lecture sur la boîte : vocal de \(playback.speakerName)"
            } else {
                statusBanner = "Écouter appuyé (sans message non lu ou carte inconnue)."
            }
            refresh()
        } catch {
            statusBanner = error.localizedDescription
        }
    }

    func setWaitForReplyBeforeNext(_ enabled: Bool) {
        guard let box else { return }
        try? box.setWaitForReplyBeforeNext(enabled: enabled)
        refresh()
    }

    func tapUnknownNfcCard() {
        guard let box else { return }
        do {
            if activeCardUid == "04INCONNUE99" {
                try box.removeNfcCard()
                activeCardUid = nil
            } else {
                try box.placeNfcCard(uid: "04INCONNUE99")
                activeCardUid = "04INCONNUE99"
            }
            refresh()
        } catch {
            statusBanner = error.localizedDescription
        }
    }

    func toggleNfcCard(uid: String) {
        guard let box else { return }
        do {
            if activeCardUid == uid {
                try box.removeNfcCard()
                activeCardUid = nil
            } else {
                try box.placeNfcCard(uid: uid)
                activeCardUid = uid
            }
            refresh()
        } catch {
            statusBanner = error.localizedDescription
        }
    }

    func startNfcPairing(for peer: FfiPeerSummary) {
        guard let box else { return }
        do {
            try box.startNfcPairingForPeer(peerNodeIdHex: peer.nodeIdHex, color: peer.color)
            statusBanner = "Mode appairage NFC activé pour « \(peer.displayName) » — cliquez sur « Poser une carte NFC vierge » !"
            refresh()
        } catch {
            statusBanner = error.localizedDescription
        }
    }

    func tapBlankNfcCard() {
        guard let box else { return }
        do {
            let uid = try box.tapBlankNfcCard()
            statusBanner = "Nouvelle carte photo NFC associée [\(uid)] !"
            refresh()
        } catch {
            statusBanner = error.localizedDescription
        }
    }

    func setWifiOnline(_ online: Bool) {
        guard let box else { return }
        try? box.setWifiOnline(online: online)
        if online, let companion {
            _ = try? box.flushOutboxTo(
                peerIrohAddrJson: companion.irohAddrJson(),
                peerNodeIdHex: companion.nodeIdHex()
            )
        }
        refresh()
    }

    func triggerBleCombo() {
        guard let box else { return }
        try? box.triggerBleSetup()
        refresh()
    }

    func simulatePowerCut() {
        guard let box else { return }
        do {
            try box.simulatePowerCut()
            activeCardUid = nil
            isHoldingRed = false
            statusBanner = "Coupure de courant brutale simulée — reprise SQLite WAL vérifiée."
            refresh()
        } catch {
            statusBanner = error.localizedDescription
        }
    }

    // MARK: - Integrated Companion Client Actions (Real Rust iroh + Zero-QR BLE Loopback)

    func runRealBleOnboarding(wifiSsid: String, wifiPassword: String, boxName: String) {
        guard let box, let companion, let snap = snapshot, let port = snap.bleLoopbackPort else {
            statusBanner = "Pont BLE loopback non prêt."
            return
        }
        do {
            if !snap.bleAdvertising {
                try box.triggerBleSetup()
            }
            // Auto-confirm physical Green press once the 2-color SAS arrives during quick test
            DispatchQueue.global().async {
                for _ in 0..<40 {
                    if let s = try? box.snapshot(), s.isAwaitingBleConfirm {
                        _ = try? box.pressGreen()
                        break
                    }
                    Thread.sleep(forTimeInterval: 0.05)
                }
            }
            let enrolled = try companion.onboardBoxViaLoopback(
                loopbackPort: port,
                wifiSsid: wifiSsid,
                wifiPassphrase: wifiPassword,
                boxName: boxName
            )
            try box.assignNfcCard(uid: "04MAMAN001", peerNodeIdHex: companion.nodeIdHex())
            statusBanner = "Maman (test intégré) appairée sans QR à « \(enrolled.displayName) » + carte NFC prête !"
            refresh()
        } catch {
            statusBanner = "Échec BLE : \(error.localizedDescription)"
            refresh()
        }
    }

    func sendCompanionTestVoice() {
        guard let companion, let snap = snapshot else { return }
        do {
            let pcm: [Int16] = (0..<24_000).map { i in
                let t = Double(i) / 24_000.0
                let env = sin(min(1.0, t * 8.0) * .pi / 2.0) * sin(min(1.0, (1.0 - t) * 8.0) * .pi / 2.0)
                return Int16((sin(2.0 * .pi * 440.0 * t) * 0.5 + sin(2.0 * .pi * 660.0 * t) * 0.3) * 14_000.0 * env)
            }
            let addr: String? = snap.wifiOnline ? snap.irohAddrJson : nil
            _ = try companion.sendVoicePcm(
                peerIrohAddrJson: addr,
                peerNodeIdHex: snap.nodeIdHex,
                pcmI16: pcm,
                durationMs: 1_000
            )
            statusBanner = snap.wifiOnline
                ? "Vocal E2EE envoyé en direct vers la boîte via iroh !"
                : "Boîte hors ligne : vocal mis en file locale côté iPhone."
            refresh()
        } catch {
            statusBanner = "Envoi impossible : \(error.localizedDescription)"
        }
    }

    func pullCompanionFromBox() {
        guard let companion, let snap = snapshot else { return }
        do {
            let pulled = try companion.pullFromBox(boxIrohAddrJson: snap.irohAddrJson)
            statusBanner = pulled > 0
                ? "\(pulled) nouveau(x) coucou(s) récupéré(s) depuis la boîte via iroh !"
                : "Aucun nouveau message en attente sur la boîte."
            refresh()
        } catch {
            statusBanner = "Synchronisation échouée : \(error.localizedDescription)"
        }
    }

    func playCompanionMessage(msgId: String) {
        guard let companion else { return }
        if let pcm = try? companion.readMessagePcm(msgId: msgId) {
            audio.play(pcm: pcm, sampleRate: 24_000)
            statusBanner = "Lecture sur l'app compagnon."
        }
    }
}

struct LiveSimulatorWorkspaceView: View {
    @StateObject private var store = LiveSimulatorStore()
    @State private var wifiSsid = "Maison-Famille-2.4G"
    @State private var wifiPass = "coucou2026"

    var body: some View {
        VStack(spacing: 0) {
            if let banner = store.statusBanner {
                HStack {
                    Image(systemName: "info.circle.fill")
                    Text(banner)
                        .font(.callout)
                    Spacer()
                    Button("OK") { store.statusBanner = nil }
                        .buttonStyle(.borderless)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .background(Color.accentColor.opacity(0.12))
            }

            HStack(spacing: 0) {
                boxConsolePane
                Divider()
                companionAndFaultsPane
            }
        }
    }

    private var boxConsolePane: some View {
        VStack(spacing: 20) {
            if let snap = store.snapshot {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(snap.boxName)
                            .font(.title2.bold())
                            .fontDesign(.rounded)
                        Text("NodeId \(snap.nodeIdHex.prefix(12))… • \(snap.stateLabel)")
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Label(
                        snap.wifiOnline ? (snap.wifiSsid ?? "Wi-Fi prêt") : "Hors ligne",
                        systemImage: snap.wifiOnline ? "wifi" : "wifi.slash"
                    )
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(snap.wifiOnline ? .green : .orange)
                }

                // Real 12× WS2812B LED Ring driven by Rust `ws2812_spi::LedRingAnimator`
                ZStack {
                    ForEach(0..<12, id: \.self) { i in
                        let c = ledDotColor(for: snap.led, index: i)
                        Circle()
                            .fill(c)
                            .shadow(color: c.opacity(0.65), radius: 6)
                            .frame(width: 14, height: 14)
                            .offset(y: -60)
                            .rotationEffect(.degrees(Double(i) * 30))
                    }
                    VStack(spacing: 4) {
                        Text(snap.isRecording ? "Parler…" : snap.stateLabel)
                            .font(.headline)
                            .fontDesign(.rounded)
                            .multilineTextAlignment(.center)
                        Text("Non lus : \(snap.unreadCount) • Outbox : \(snap.outboxCount)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                        if snap.ampShutdown {
                            Label("Ampli SD coupé", systemImage: "speaker.slash.fill")
                                .font(.caption2)
                                .foregroundStyle(.red)
                        }
                    }
                    .frame(width: 112)
                }
                .frame(width: 160, height: 160)

                if snap.isAwaitingBleConfirm {
                    HStack(spacing: 12) {
                        Image(systemName: "checkmark.shield.fill")
                            .font(.title2)
                            .foregroundStyle(.green)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Confirmation BLE (2 couleurs)")
                                .font(.subheadline.bold())
                            Text("Appuyez sur Vert (Écouter) pour confirmer ou Rouge (Parler) pour refuser.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                    }
                    .padding(12)
                    .background(Color.green.opacity(0.14), in: RoundedRectangle(cornerRadius: 12))
                }

                // Highlighted Blank NFC Card Tap Banner whenever box is in NfcPairingMode!
                if snap.isNfcPairing {
                    HStack(spacing: 12) {
                        Image(systemName: "wave.3.up.circle.fill")
                            .font(.title2)
                            .foregroundStyle(ringColor(for: snap.led))
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Appairage carte NFC en cours")
                                .font(.subheadline.bold())
                            Text("Pour : \(snap.nfcPairingPeerName ?? "Contact")")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button {
                            store.tapBlankNfcCard()
                        } label: {
                            Label("Poser une carte vierge", systemImage: "plus.rectangle.fill")
                        }
                        .buttonStyle(.borderedProminent)
                    }
                    .padding(12)
                    .background(ringColor(for: snap.led).opacity(0.14), in: RoundedRectangle(cornerRadius: 12))
                }

                // Twin Tactile Arcade Buttons (Red Parler / Green Écouter)
                HStack(spacing: 36) {
                    Button { store.toggleRedTalk() } label: {
                        VStack(spacing: 6) {
                            Circle()
                                .fill(Color(red: 0.85, green: 0.22, blue: 0.16))
                                .frame(width: 74, height: 74)
                                .overlay(
                                    Image(systemName: store.isHoldingRed ? "stop.fill" : "mic.fill")
                                        .font(.title2)
                                        .foregroundStyle(.white)
                                )
                                .scaleEffect(store.isHoldingRed ? 0.94 : 1.0)
                            Text(store.isHoldingRed ? "Relâcher (Envoyer)" : "Parler")
                                .font(.caption.weight(.semibold))
                        }
                    }
                    .buttonStyle(.plain)

                    Button { store.pressGreenListen() } label: {
                        VStack(spacing: 6) {
                            Circle()
                                .fill(Color(red: 0.10, green: 0.50, blue: 0.27))
                                .frame(width: 74, height: 74)
                                .overlay(
                                    Image(systemName: "play.fill")
                                        .font(.title2)
                                        .foregroundStyle(.white)
                                )
                            Text("Écouter")
                                .font(.caption.weight(.semibold))
                        }
                    }
                    .buttonStyle(.plain)
                }

                // Virtual NFC Photo Cards from real SQLite `nfc_cards`
                VStack(alignment: .leading, spacing: 8) {
                    Text("Cartes photo NFC posables (SQLite réel)")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    if snap.nfcCards.isEmpty {
                        Text("Aucune carte associée. Connectez votre iPhone Simulator (copiez le QR à droite) puis associez une carte photo !")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 10) {
                                ForEach(snap.nfcCards, id: \.cardUid) { card in
                                    Button {
                                        store.toggleNfcCard(uid: card.cardUid)
                                    } label: {
                                        HStack(spacing: 6) {
                                            Circle()
                                                .fill(swiftColor(card.color))
                                                .frame(width: 9, height: 9)
                                            Text(card.peerName)
                                                .font(.caption.weight(.semibold))
                                        }
                                        .padding(.horizontal, 12)
                                        .padding(.vertical, 7)
                                        .background(
                                            store.activeCardUid == card.cardUid
                                            ? swiftColor(card.color).opacity(0.25)
                                            : Color.secondary.opacity(0.12),
                                            in: Capsule()
                                        )
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                        }
                    }

                    // Show any paired peers that don't have an NFC card yet so you can pair in 1 click!
                    let cardPeerIds = Set(snap.nfcCards.map(\.peerNodeIdHex))
                    let peersWithoutCard = snap.peers.filter { !cardPeerIds.contains($0.nodeIdHex) }
                    if !peersWithoutCard.isEmpty {
                        HStack(spacing: 8) {
                            Text("Sans carte NFC :")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                            ForEach(peersWithoutCard, id: \.nodeIdHex) { peer in
                                Button {
                                    store.startNfcPairing(for: peer)
                                } label: {
                                    Label("+ Carte \(peer.displayName)", systemImage: "plus.circle")
                                        .font(.caption)
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                Divider()

                // Live Rust hardware & crypto event log
                VStack(alignment: .leading, spacing: 6) {
                    Text("Journal matériel & crypto Rust")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 4) {
                            ForEach(Array(snap.recentLogs.enumerated()), id: \.offset) { _, line in
                                Text(line)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                    .frame(maxHeight: 120)
                }
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var companionAndFaultsPane: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if let snap = store.snapshot {
                    Text("1. Connecter ton iPhone Simulator (CoucouIOS)")
                        .font(.headline)
                        .fontDesign(.rounded)

                    if let port = snap.simHttpPort {
                        Text("Pont live actif : 127.0.0.1:\(port)")
                            .font(.caption.monospaced())
                            .foregroundStyle(.green)
                    }

                    Button { store.triggerBleCombo() } label: {
                        Label("Maintenir Rouge + Vert 5 s (Mode BLE)", systemImage: "antenna.radiowaves.left.and.right")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)

                    Text("BLE : \(snap.bleName) (\(snap.bleAdvertising ? "actif" : "coupé")). Cliquez ci-dessus puis lancez l'assistant dans CoucouIOS (sans QR code !).")
                        .font(.caption)
                        .foregroundStyle(.secondary)

                    Divider()

                    Text("2. Contacts enregistrés dans la boîte (\(snap.peers.count))")
                        .font(.subheadline.weight(.semibold))

                    if snap.peers.isEmpty {
                        Text("Aucun appareil appairé pour l'instant.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        let cardPeerIds = Set(snap.nfcCards.map(\.peerNodeIdHex))
                        ForEach(snap.peers, id: \.nodeIdHex) { peer in
                            HStack(spacing: 8) {
                                Circle()
                                    .fill(swiftColor(peer.color))
                                    .frame(width: 9, height: 9)
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(peer.displayName)
                                        .font(.caption.weight(.semibold))
                                    Text(cardPeerIds.contains(peer.nodeIdHex) ? "Carte NFC prête" : "Sans carte NFC")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                if !cardPeerIds.contains(peer.nodeIdHex) {
                                    Button("Associer carte") {
                                        store.startNfcPairing(for: peer)
                                    }
                                    .controlSize(.small)
                                }
                            }
                            .padding(8)
                            .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                        }
                    }

                    Divider()

                    DisclosureGroup("Test rapide intégré (Maman • iroh direct)") {
                        VStack(alignment: .leading, spacing: 10) {
                            if store.companionPeers.isEmpty {
                                TextField("SSID 2,4 GHz", text: $wifiSsid)
                                    .textFieldStyle(.roundedBorder)
                                SecureField("Mot de passe Wi-Fi", text: $wifiPass)
                                    .textFieldStyle(.roundedBorder)
                                Button {
                                    store.runRealBleOnboarding(
                                        wifiSsid: wifiSsid,
                                        wifiPassword: wifiPass,
                                        boxName: snap.boxName
                                    )
                                } label: {
                                    Label("Appairer Maman (test rapide)", systemImage: "wave.3.right")
                                        .frame(maxWidth: .infinity)
                                }
                                .buttonStyle(.bordered)
                            } else {
                                HStack {
                                    Button {
                                        store.sendCompanionTestVoice()
                                    } label: {
                                        Label("Coucou de Maman", systemImage: "mic.fill")
                                    }
                                    .buttonStyle(.bordered)

                                    Button {
                                        store.pullCompanionFromBox()
                                    } label: {
                                        Label("Pull", systemImage: "arrow.down.circle")
                                    }
                                    .buttonStyle(.bordered)
                                }
                            }
                        }
                        .padding(.top, 8)
                    }
                    .font(.subheadline.weight(.semibold))

                    Divider()

                    Text("3. Injection de pannes")
                        .font(.subheadline.weight(.semibold))

                    Toggle(
                        "Wi-Fi boîte connecté",
                        isOn: Binding(
                            get: { snap.wifiOnline },
                            set: { store.setWifiOnline($0) }
                        )
                    )

                    Toggle(
                        "1 message avant réponse",
                        isOn: Binding(
                            get: { snap.waitForReplyBeforeNext },
                            set: { store.setWaitForReplyBeforeNext($0) }
                        )
                    )

                    Button { store.tapUnknownNfcCard() } label: {
                        Label(
                            store.activeCardUid == "04INCONNUE99" ? "Retirer carte inconnue" : "Tester carte NFC inconnue",
                            systemImage: "questionmark.circle"
                        )
                        .frame(maxWidth: .infinity)
                    }

                    Button { store.triggerBleCombo() } label: {
                        Label("Simuler Rouge + Vert 5 s (BLE)", systemImage: "antenna.radiowaves.left.and.right")
                            .frame(maxWidth: .infinity)
                    }

                    Button(role: .destructive) { store.simulatePowerCut() } label: {
                        Label("Débrancher brutalement (test WAL)", systemImage: "bolt.slash.fill")
                            .frame(maxWidth: .infinity)
                    }
                }
            }
            .padding(20)
        }
        .frame(width: 360)
    }

    private func ledDotColor(for led: FfiLedVisualState, index: Int) -> Color {
        if index < led.pixelsRgb.count {
            let packed = led.pixelsRgb[index]
            let r = Double((packed >> 16) & 0xFF) / 255.0
            let g = Double((packed >> 8) & 0xFF) / 255.0
            let b = Double(packed & 0xFF) / 255.0
            // Subtle dim chassis baseline so unlit LED holes remain visible on screen
            let level = Double(max(led.brightnessPct, 12)) / 35.0
            let scale = min(max(level, 0.35), 1.15)
            return Color(
                red: max(0.06, min(1.0, r * scale)),
                green: max(0.06, min(1.0, g * scale)),
                blue: max(0.06, min(1.0, b * scale))
            )
        }
        return ringColor(for: led)
    }

    private func sasSwiftColor(_ c: FfiSasColor) -> Color {
        switch c {
        case .red: Color(red: 0.92, green: 0.14, blue: 0.12)
        case .yellow: Color(red: 0.96, green: 0.78, blue: 0.0)
        case .green: Color(red: 0.08, green: 0.78, blue: 0.24)
        case .blue: Color(red: 0.10, green: 0.36, blue: 0.96)
        case .purple: Color(red: 0.58, green: 0.18, blue: 0.92)
        case .pink: Color(red: 0.92, green: 0.12, blue: 0.56)
        case .white: Color(red: 0.97, green: 0.96, blue: 0.94)
        }
    }

    private func ringColor(for led: FfiLedVisualState) -> Color {
        switch led.patternName {
        case "ble_blue": return Color(red: 0.12, green: 0.40, blue: 0.72)
        case "recording_red", "factory_reset_hold", "factory_reset_confirm": return Color(red: 0.85, green: 0.22, blue: 0.16)
        case "idle_offline": return Color.orange
        case "sent_confirm", "playing_green": return Color(red: 0.10, green: 0.50, blue: 0.27)
        case "card_selected", "color_preview", "unread_pulse", "nfc_pairing":
            if let c = led.color { return swiftColor(c) }
            return Color.green
        default: return Color.green.opacity(0.45)
        }
    }

    private func swiftColor(_ c: FfiContactColor) -> Color {
        switch c {
        case .coquelicot: Color(red: 0.86, green: 0.15, blue: 0.15)
        case .mandarine: Color(red: 0.92, green: 0.39, blue: 0.05)
        case .tournesol: Color(red: 0.90, green: 0.69, blue: 0.0)
        case .prairie: Color(red: 0.09, green: 0.54, blue: 0.27)
        case .lagon: Color(red: 0.03, green: 0.57, blue: 0.60)
        case .ciel: Color(red: 0.09, green: 0.34, blue: 0.84)
        case .framboise: Color(red: 0.85, green: 0.12, blue: 0.48)
        case .neige: Color(red: 0.96, green: 0.95, blue: 0.93)
        }
    }
}
