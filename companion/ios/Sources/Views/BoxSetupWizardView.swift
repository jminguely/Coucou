import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// 5-step zero-jargon Box Setup Wizard (`PRODUCT.md` Journey 2 — < 3 min to first "Coucou!").
/// - On physical iPhone: runs 100% REAL encrypted `CoreBluetooth` GATT onboarding with the Pi 3B (`BlueZ`).
/// - On Xcode iOS Simulator (`#if DEBUG && targetEnvironment(simulator)`): connects LIVE to `CoucouSimulator.app`.
struct BoxSetupWizardView: View {
    @Bindable var store: CoucouAppStore
    let ownerName: String

    @Environment(\.dismiss) private var dismiss
    @State private var step = 1
    @State private var qrInput = ""
    @State private var currentConnectedSsid: String?
    @State private var isBoxWifiOnline = false
    @State private var showWifiChangeForm = false
    @State private var discoveredNetworks: [String] = []
    @State private var selectedWifi = ""
    @State private var wifiPassword = ""
    @State private var boxName = "Boîte de Léo"
    @State private var sentTestVoice = false

    @State private var isConnecting = false
    @State private var statusText: String?
    @State private var showCameraScanner = false
    @State private var errorMessage: String?

    // Real physical iPhone CoreBluetooth + Rust encrypted BLE session
    @State private var bleTransport: CoreBluetoothOnboardingTransport?
    @State private var bleSession: CoucouBleClientSession?
    @State private var enrolledRealBoxID: UUID?

    // Simulator bridge state (DEBUG + Simulator only)
    @State private var connectedSimPort: Int?
    @State private var enrolledPeerNodeIdHex: String?
    @State private var parsedQrSecret: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    if let errorMessage {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                                .padding(.top, 2)
                            Text(errorMessage)
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(CoucouTheme.inkPrimary)
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 0)
                        }
                        .padding(12)
                        .background(CoucouTheme.talkRedFill.opacity(0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }

                switch step {
                case 1:
                    Text("Brancher la boîte Coucou")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text("Branchez la boîte sur secteur. Dès que l’anneau lumineux est bleu, appuyez sur Continuer.")
                        .foregroundStyle(CoucouTheme.inkSecondary)

                    LiveLedRingPreview(
                        ringColor: CoucouTheme.bleBlue,
                        centerSymbol: "powerplug.fill",
                        caption: "L’anneau bleu indique que la boîte attend son premier réglage."
                    )

                    DisclosureGroup("L’anneau ne devient pas bleu ?") {
                        Text("Maintenez les deux boutons Rouge et Vert ensemble pendant 5 secondes pour activer le mode réglage pendant 3 minutes.")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .padding(.top, 6)
                    }
                    .font(.subheadline.weight(.medium))

                    Spacer()
                    primaryButton("L’anneau est bleu — Continuer") {
                        errorMessage = nil
                        step = 2
                    }

                case 2:
                    Text("Scanner le QR sous la boîte")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text("Retournez la boîte et scannez le QR code imprimé dessous. La connexion Bluetooth sécurisée se fait automatiquement.")
                        .foregroundStyle(CoucouTheme.inkSecondary)

                    Button {
                        showCameraScanner = true
                    } label: {
                        Label(
                            qrInput.isEmpty ? "Ouvrir la caméra pour scanner le QR" : "QR scanné — Rescanner",
                            systemImage: qrInput.isEmpty ? "qrcode.viewfinder" : "checkmark.circle.fill"
                        )
                        .font(.headline)
                        .foregroundStyle(.white)
                        .frame(maxWidth: .infinity, minHeight: 54)
                        .background(qrInput.isEmpty ? CoucouTheme.bleBlue : CoucouTheme.listenGreenFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    .buttonStyle(.plain)

                    DisclosureGroup("Ou coller le lien QR manuellement") {
                        VStack(alignment: .leading, spacing: 10) {
                            TextField("coucou://setup/v1?ble=…", text: $qrInput)
                                .textFieldStyle(.roundedBorder)
                                .font(.caption.monospaced())
                            Button {
                                #if canImport(UIKit)
                                if let clip = UIPasteboard.general.string {
                                    qrInput = clip
                                    errorMessage = nil
                                }
                                #endif
                            } label: {
                                Label("Coller depuis le presse-papiers", systemImage: "doc.on.clipboard")
                                    .font(.footnote.weight(.semibold))
                            }
                            .buttonStyle(.bordered)
                        }
                        .padding(.top, 8)
                    }
                    .font(.subheadline.weight(.medium))

                    if let statusText {
                        HStack(spacing: 10) {
                            ProgressView()
                            Text(statusText)
                                .font(.footnote)
                                .foregroundStyle(CoucouTheme.inkSecondary)
                        }
                    }

                    Spacer()
                    primaryButton(isConnecting ? "Connexion Bluetooth…" : "Connexion Bluetooth sécurisée") {
                        Task { await connectBleAndScanWifi() }
                    }
                    .disabled(qrInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isConnecting)

                case 3:
                    Text("Wi-Fi de la boîte")
                        .font(.title2.bold())
                        .fontDesign(.rounded)

                    if let currentSsid = currentConnectedSsid, !showWifiChangeForm {
                        VStack(alignment: .leading, spacing: 14) {
                            HStack(spacing: 12) {
                                Image(systemName: isBoxWifiOnline ? "wifi" : "wifi.exclamationmark")
                                    .font(.title2.weight(.semibold))
                                    .foregroundStyle(.white)
                                    .frame(width: 44, height: 44)
                                    .background(
                                        isBoxWifiOnline ? CoucouTheme.listenGreenFill : CoucouTheme.statusOffline,
                                        in: Circle()
                                    )
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(isBoxWifiOnline ? "Déjà connectée à « \(currentSsid) »" : "Réseau actuel : « \(currentSsid) »")
                                        .font(.headline)
                                        .fontDesign(.rounded)
                                        .foregroundStyle(CoucouTheme.inkPrimary)
                                        .fixedSize(horizontal: false, vertical: true)
                                    Text(isBoxWifiOnline ? "Connexion Internet vérifiée ✓" : "Connectée au Wi-Fi (accès Internet en attente)")
                                        .font(.footnote)
                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                Spacer(minLength: 0)
                            }
                            .padding(16)
                            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 16, style: .continuous)
                                    .stroke(isBoxWifiOnline ? CoucouTheme.listenGreenFill.opacity(0.45) : CoucouTheme.hairline, lineWidth: 1.5)
                            )

                            primaryButton("Continuer avec « \(currentSsid) »") {
                                errorMessage = nil
                                selectedWifi = currentSsid
                                step = 4
                            }

                            Button {
                                errorMessage = nil
                                showWifiChangeForm = true
                            } label: {
                                Label("Changer de réseau Wi-Fi", systemImage: "arrow.triangle.2.circlepath")
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(CoucouTheme.inkPrimary)
                                    .frame(maxWidth: .infinity, minHeight: 48)
                                    .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                                    .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(CoucouTheme.hairline))
                            }
                            .buttonStyle(.plain)
                        }
                    } else {
                        Text("Choisissez le réseau Wi-Fi 2,4 GHz détecté par la boîte.")
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .fixedSize(horizontal: false, vertical: true)

                        if !discoveredNetworks.isEmpty {
                            Picker("Réseau Wi-Fi", selection: $selectedWifi) {
                                ForEach(discoveredNetworks, id: \.self) { ssid in
                                    Text(ssid).tag(ssid)
                                }
                            }
                            .pickerStyle(.inline)
                            .frame(maxHeight: 115)
                        }

                        TextField("Nom du réseau Wi-Fi (SSID)", text: $selectedWifi)
                            .padding(12)
                            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(CoucouTheme.hairline))

                        SecureField("Mot de passe Wi-Fi (8 car. min)", text: $wifiPassword)
                            .padding(12)
                            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(CoucouTheme.hairline))

                        Text("Astuce : le Raspberry Pi 3B utilise uniquement la bande Wi-Fi 2,4 GHz.")
                            .font(.caption)
                            .foregroundStyle(CoucouTheme.inkTertiary)
                            .fixedSize(horizontal: false, vertical: true)

                        if let statusText {
                            HStack(spacing: 10) {
                                ProgressView()
                                Text(statusText)
                                    .font(.footnote)
                                    .foregroundStyle(CoucouTheme.inkSecondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }

                        primaryButton(isConnecting ? "Connexion Wi-Fi…" : "Connecter la boîte au Wi-Fi") {
                            Task { await configureWifiAndProceed() }
                        }
                        .disabled(selectedWifi.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || wifiPassword.count < 8 || isConnecting)
                        .padding(.top, 8)

                        if let currentSsid = currentConnectedSsid {
                            Button("Annuler — Garder « \(currentSsid) »") {
                                errorMessage = nil
                                selectedWifi = currentSsid
                                showWifiChangeForm = false
                            }
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .frame(maxWidth: .infinity)
                        }
                    }

                case 4:
                    Text("Donner un nom à cette boîte")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    LiveLedRingPreview(
                        ringColor: CoucouTheme.listenGreenGlyph,
                        centerSymbol: "checkmark",
                        caption: "« Coucou ! Je suis connectée ! »"
                    )
                    TextField("Ex. Boîte de Léo", text: $boxName)
                        .padding(14)
                        .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(CoucouTheme.hairline))

                    if let statusText {
                        HStack(spacing: 10) {
                            ProgressView()
                            Text(statusText)
                                .font(.footnote)
                                .foregroundStyle(CoucouTheme.inkSecondary)
                        }
                    }

                    Spacer()
                    primaryButton(isConnecting ? "Appairage sécurisé…" : "Valider et appairer") {
                        Task { await finishRealOrSimEnrollment() }
                    }
                    .disabled(boxName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isConnecting)

                default:
                    Text("Envoyez votre premier coucou !")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text("Appuyez sur le bouton rouge pour envoyer un petit bonjour à \(boxName). Vous l’entendrez carillonner tout de suite sur la boîte.")
                        .foregroundStyle(CoucouTheme.inkSecondary)

                    Button {
                        Task { await sendFirstTestVoice() }
                    } label: {
                        Label(
                            sentTestVoice ? "Coucou envoyé ! Appuyez sur Vert sur la boîte" : "Envoyer un coucou d’essai",
                            systemImage: sentTestVoice ? "checkmark.circle.fill" : "mic.fill"
                        )
                        .font(.headline)
                        .foregroundStyle(.white)
                        .frame(maxWidth: .infinity, minHeight: 58)
                        .background(sentTestVoice ? CoucouTheme.listenGreenFill : CoucouTheme.talkRedFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    }
                    .buttonStyle(.plain)

                    Spacer()
                    primaryButton("Terminer l’installation") {
                        if enrolledRealBoxID == nil {
                            store.completeBoxSetup(
                                ownerName: ownerName,
                                boxName: boxName,
                                wifiSsid: selectedWifi.isEmpty ? "Wi-Fi 2,4 GHz" : selectedWifi,
                                sentFirstTestVoice: sentTestVoice,
                                simPort: connectedSimPort,
                                myPeerNodeIdHex: enrolledPeerNodeIdHex
                            )
                        }
                        dismiss()
                    }
                }
                }
                .padding(24)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Fermer") {
                        Task { await bleTransport?.disconnect() }
                        dismiss()
                    }
                }
            }
            .sheet(isPresented: $showCameraScanner) {
                QRCodeScannerSheet(
                    title: "QR sous la boîte",
                    subtitle: "Visez le QR code imprimé sous le boîtier Coucou.",
                    expectedPrefix: "coucou://setup/v1?"
                ) { scanned in
                    qrInput = scanned
                    errorMessage = nil
                    Task { await connectBleAndScanWifi() }
                }
            }
        }
    }

    // MARK: - Step 2: Real CoreBluetooth BLE Handshake + 2.4 GHz Wi-Fi Scan

    private func connectBleAndScanWifi() async {
        errorMessage = nil
        let rawQr = qrInput.trimmingCharacters(in: .whitespacesAndNewlines)

        #if DEBUG && targetEnvironment(simulator)
        if let parsed = SimBoxBridgeClient.parseSetupQr(rawQr) {
            connectedSimPort = parsed.simPort
            parsedQrSecret = parsed.secretB64
            discoveredNetworks = ["Maison-Famille-2.4G", "Livebox-Salon"]
            selectedWifi = discoveredNetworks[0]
            step = 3
            return
        }
        #endif

        isConnecting = true
        statusText = "Recherche Bluetooth de la boîte…"
        defer {
            isConnecting = false
            statusText = nil
        }

        do {
            let session = try CoucouBleClientSession(setupQrUri: rawQr)
            let transport = CoreBluetoothOnboardingTransport()
            try await transport.connect(bleName: session.bleName())

            statusText = "Authentification cryptographique du QR…"
            let helloReply = try await transport.sendFrame(session.clientHelloBytes())
            try session.verifyHelloReply(reply: helloReply)

            statusText = "Scan des réseaux Wi-Fi 2,4 GHz par la boîte…"
            let scanReq = try session.encryptScanWifi()
            let scanReply = try await transport.sendFrame(scanReq)
            let scan = try session.decryptWifiScan(reply: scanReply)

            bleSession = session
            bleTransport = transport
            currentConnectedSsid = scan.currentSsid
            isBoxWifiOnline = scan.isOnline
            showWifiChangeForm = (scan.currentSsid == nil)
            discoveredNetworks = scan.networks.map(\.ssid)
            if let current = scan.currentSsid {
                selectedWifi = current
            } else if let first = discoveredNetworks.first {
                selectedWifi = first
            }
            step = 3
        } catch {
            await bleTransport?.disconnect()
            bleTransport = nil
            bleSession = nil
            errorMessage = error.localizedDescription
        }
    }

    // MARK: - Step 3: Encrypted Wi-Fi Configuration over BLE

    private func configureWifiAndProceed() async {
        errorMessage = nil
        let ssid = selectedWifi.trimmingCharacters(in: .whitespacesAndNewlines)

        #if DEBUG && targetEnvironment(simulator)
        if let port = connectedSimPort, let secret = parsedQrSecret {
            isConnecting = true
            defer { isConnecting = false }
            do {
                let res = try await SimBoxBridgeClient.enroll(
                    port: port,
                    qrSecretB64: secret,
                    adminName: ownerName,
                    wifiSsid: ssid,
                    wifiPass: wifiPassword,
                    boxName: boxName
                )
                enrolledPeerNodeIdHex = res.peer_node_id_hex
                boxName = res.box_name
                step = 4
            } catch {
                errorMessage = error.localizedDescription
            }
            return
        }
        #endif

        guard let session = bleSession, let transport = bleTransport else {
            errorMessage = "Session Bluetooth interrompue. Revenez à l’étape précédente."
            return
        }

        isConnecting = true
        statusText = "Connexion de la boîte au réseau « \(ssid) »…"
        defer {
            isConnecting = false
            statusText = nil
        }

        do {
            let req = try session.encryptConfigureWifi(ssid: ssid, passphrase: wifiPassword)
            let reply = try await transport.sendFrame(req)
            let connectedSsid = try session.decryptWifiConfigured(reply: reply)
            selectedWifi = connectedSsid
            step = 4
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // MARK: - Step 4: Admin Enrollment + FinishSetup over BLE -> iroh Handoff

    private func finishRealOrSimEnrollment() async {
        errorMessage = nil

        #if DEBUG && targetEnvironment(simulator)
        if connectedSimPort != nil {
            step = 5
            return
        }
        #endif

        guard let session = bleSession, let transport = bleTransport else {
            step = 5
            return
        }

        isConnecting = true
        statusText = "Enregistrement de votre iPhone comme Parent Admin…"
        defer {
            isConnecting = false
            statusText = nil
        }

        do {
            let cleanName = boxName.trimmingCharacters(in: .whitespacesAndNewlines)
            let client = try await store.prepareClient(displayName: ownerName.isEmpty ? "Parent" : ownerName)
            let enrollReq = try session.encryptEnrollAdmin(client: client, boxName: cleanName)
            let enrollReply = try await transport.sendFrame(enrollReq)
            let enrolled = try session.decryptAdminEnrolled(client: client, reply: enrollReply)

            statusText = "Fermeture du Bluetooth et passage en P2P chiffré…"
            if let finReq = try? session.encryptFinishSetup() {
                _ = try? await transport.sendFrame(finReq)
            }
            await transport.disconnect()
            bleTransport = nil
            bleSession = nil

            let boxID = await store.registerBleEnrolledBox(
                ownerName: ownerName.isEmpty ? "Parent" : ownerName,
                enrolled: enrolled,
                wifiSsid: selectedWifi.isEmpty ? "Wi-Fi 2,4 GHz" : selectedWifi
            )
            enrolledRealBoxID = boxID
            step = 5
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // MARK: - Step 5: Real First "Coucou!" Test Voice

    private func sendFirstTestVoice() async {
        if let realID = enrolledRealBoxID {
            store.sendVoiceMessage(to: realID, durationSeconds: 2, pcmSamples: [])
            sentTestVoice = true
            return
        }
        #if DEBUG && targetEnvironment(simulator)
        if let port = connectedSimPort, let peer = enrolledPeerNodeIdHex {
            try? await SimBoxBridgeClient.sendVoice(port: port, peerNodeIdHex: peer, durationMs: 3_000)
        }
        #endif
        sentTestVoice = true
    }

    private func primaryButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.headline)
                .fontDesign(.rounded)
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity, minHeight: 52)
                .background(CoucouTheme.talkRedFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .buttonStyle(.plain)
    }
}
