import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Zero-QR, Ready-Out-of-the-Box 5-step Box Setup Wizard:
/// 1. Hold Red + Green 5 s -> auto-discover nearby `Coucou-XXXX` over Bluetooth
/// 2. Verify 2-color LED ring duo (6 left + 6 right LEDs) -> press Green button on the box
/// 3. Configure (or keep) 2.4 GHz Wi-Fi
/// 4. Name the box & enroll Parent Admin (skipped if box already has an Admin -> Wi-Fi-only mode)
/// 5. Send first test "Coucou!"
struct BoxSetupWizardView: View {
    @Bindable var store: CoucouAppStore
    let ownerName: String

    @Environment(\.dismiss) private var dismiss
    @State private var step = 1

    // Step 1: Nearby BLE discovery
    @State private var isScanningBle = false
    @State private var discoveredBoxes: [DiscoveredCoucouBox] = []

    // Step 2: 2-color visual SAS confirmation + Green button polling
    @State private var challenge: FfiBleHandshakeChallenge?
    @State private var isWaitingGreenConfirm = false
    @State private var confirmPollTask: Task<Void, Never>?

    // Step 3: Wi-Fi 2.4 GHz
    @State private var currentConnectedSsid: String?
    @State private var isBoxWifiOnline = false
    @State private var showWifiChangeForm = false
    @State private var discoveredNetworks: [String] = []
    @State private var selectedWifi = ""
    @State private var wifiPassword = ""
    @State private var wifiOnlyCompleted = false

    // Step 4 & 5
    @State private var boxName = "Boîte de Léo"
    @State private var sentTestVoice = false
    @State private var detectedBoxFirmware: String?
    @State private var latestFirmwareAvailable: String?
    @State private var isUpdatingOnboardingBox = false
    @State private var onboardingOtaMessage: String?
    @State private var onboardingOtaError = false

    @State private var isConnecting = false
    @State private var statusText: String?
    @State private var errorMessage: String?

    // Real physical iPhone CoreBluetooth + Rust encrypted BLE session
    @State private var bleTransport: CoreBluetoothOnboardingTransport?
    @State private var bleSession: CoucouBleClientSession?
    @State private var enrolledRealBoxID: UUID?

    // Simulator bridge state (DEBUG + Simulator only)
    @State private var connectedSimPort: Int?
    @State private var enrolledPeerNodeIdHex: String?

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
                        stepOneDiscoverView
                    case 2:
                        stepTwoVerifyColorsView
                    case 3:
                        stepThreeWifiView
                    case 4:
                        stepFourNameBoxView
                    default:
                        stepFiveCompleteView
                    }
                }
                .padding(24)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Fermer") {
                        cleanupAndDismiss()
                    }
                }
            }
            .onDisappear {
                confirmPollTask?.cancel()
                bleTransport?.stopDiscovery()
            }
        }
    }

    // MARK: - Step 1: Hold Red + Green 5s & Nearby BLE Discovery

    private var stepOneDiscoverView: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Allumer le mode réglage")
                .font(.title2.bold())
                .fontDesign(.rounded)
            Text("Branchez la boîte Coucou, puis maintenez les deux boutons Rouge et Vert ensemble pendant 5 secondes jusqu’à ce que l’anneau scintille en bleu.")
                .foregroundStyle(CoucouTheme.inkSecondary)
                .fixedSize(horizontal: false, vertical: true)

            LiveLedRingPreview(
                ringColor: CoucouTheme.bleBlue,
                centerSymbol: "hand.tap.fill",
                caption: "Rouge + Vert pendant 5 s → anneau bleu scintillant (3 min)"
            )

            if isScanningBle || !discoveredBoxes.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        if isScanningBle {
                            ProgressView()
                                .controlSize(.small)
                        }
                        Text(discoveredBoxes.isEmpty ? "Recherche de votre boîte Coucou à proximité…" : "Boîtes détectées à proximité :")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(CoucouTheme.inkPrimary)
                    }

                    ForEach(discoveredBoxes) { box in
                        Button {
                            Task { await connectAndStartSasHandshake(box: box) }
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "dot.radiowaves.left.and.right")
                                    .font(.title3.weight(.semibold))
                                    .foregroundStyle(.white)
                                    .frame(width: 42, height: 42)
                                    .background(CoucouTheme.bleBlue, in: Circle())
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(box.name)
                                        .font(.headline)
                                        .fontDesign(.rounded)
                                        .foregroundStyle(CoucouTheme.inkPrimary)
                                    Text("À proximité (signal \(box.rssi) dBm) — Toucher pour associer")
                                        .font(.caption)
                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                }
                                Spacer(minLength: 0)
                                Image(systemName: "chevron.right")
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(CoucouTheme.inkTertiary)
                            }
                            .padding(14)
                            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 16, style: .continuous)
                                    .stroke(CoucouTheme.bleBlue.opacity(0.35), lineWidth: 1.5)
                            )
                        }
                        .buttonStyle(.plain)
                        .disabled(isConnecting)
                    }
                }
            }

            if let statusText {
                HStack(spacing: 10) {
                    ProgressView()
                    Text(statusText)
                        .font(.footnote)
                        .foregroundStyle(CoucouTheme.inkSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            primaryButton(isScanningBle ? "Relancer la recherche Bluetooth" : "L’anneau scintille en bleu — Rechercher") {
                startNearbyBleScan()
            }
            .disabled(isConnecting)

            #if DEBUG && targetEnvironment(simulator)
            Button {
                Task { await connectToMacSimulator() }
            } label: {
                Label("Connecter au Simulateur macOS (127.0.0.1:19420)", systemImage: "desktopcomputer")
                    .font(.footnote.weight(.semibold))
                    .frame(maxWidth: .infinity, minHeight: 44)
            }
            .buttonStyle(.bordered)
            #endif
        }
    }

    // MARK: - Step 2: 2-Color Visual SAS + Physical Green Button Confirmation

    private var stepTwoVerifyColorsView: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Vérifier les 2 couleurs")
                .font(.title2.bold())
                .fontDesign(.rounded)

            if let ch = challenge {
                if ch.hasExistingAdmin {
                    HStack(spacing: 8) {
                        Image(systemName: "lock.shield.fill")
                            .foregroundStyle(CoucouTheme.bleBlue)
                        Text("Boîte déjà configurée : seul le Wi-Fi pourra être modifié (vos contacts et messages restent protégés).")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(CoucouTheme.inkPrimary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(12)
                    .background(CoucouTheme.bleBlue.opacity(0.10), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }

                Text("Regardez l’anneau lumineux de votre boîte. Affiche-t-il bien **\(ch.colorsLabel)** ?")
                    .foregroundStyle(CoucouTheme.inkSecondary)
                    .fixedSize(horizontal: false, vertical: true)

                SasDuoLedRingPreview(
                    leftColor: sasSwiftColor(ch.leftColor),
                    rightColor: sasSwiftColor(ch.rightColor),
                    leftIsWhite: ch.leftColor == .white,
                    rightIsWhite: ch.rightColor == .white,
                    label: ch.colorsLabel
                )

                HStack(spacing: 12) {
                    Circle()
                        .fill(CoucouTheme.listenGreenFill)
                        .frame(width: 36, height: 36)
                        .overlay(Image(systemName: "checkmark").font(.headline.bold()).foregroundStyle(.white))
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Si les couleurs correspondent :")
                            .font(.subheadline.bold())
                            .foregroundStyle(CoucouTheme.inkPrimary)
                        Text("Appuyez sur le gros bouton **Vert** de la boîte pour confirmer.")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(14)
                .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(CoucouTheme.listenGreenFill.opacity(0.4)))

                if isWaitingGreenConfirm {
                    HStack(spacing: 10) {
                        ProgressView()
                        Text(statusText ?? "En attente de l’appui sur le bouton Vert de la boîte…")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }

                Button("Les couleurs ne correspondent pas — Annuler") {
                    Task { await cancelSasAndReturnToStepOne() }
                }
                .font(.footnote.weight(.semibold))
                .foregroundStyle(CoucouTheme.talkRedGlyph)
                .frame(maxWidth: .infinity)
                .padding(.top, 4)
            }
        }
    }

    // MARK: - Step 3: Wi-Fi 2.4 GHz Configuration

    private var stepThreeWifiView: some View {
        VStack(alignment: .leading, spacing: 20) {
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

                    primaryButton(challenge?.hasExistingAdmin == true ? "Garder « \(currentSsid) » et terminer" : "Continuer avec « \(currentSsid) »") {
                        errorMessage = nil
                        selectedWifi = currentSsid
                        if challenge?.hasExistingAdmin == true {
                            Task { await finishWifiOnlyReconfiguration() }
                        } else {
                            step = 4
                        }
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
        }
    }

    // MARK: - Step 4: Name Box & Enroll First Admin

    private var stepFourNameBoxView: some View {
        VStack(alignment: .leading, spacing: 20) {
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

            primaryButton(isConnecting ? "Appairage sécurisé…" : "Valider et appairer") {
                Task { await finishRealOrSimEnrollment() }
            }
            .disabled(boxName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isConnecting)
        }
    }

    // MARK: - Step 5: Completion / First Test Voice

    private var stepFiveCompleteView: some View {
        VStack(alignment: .leading, spacing: 20) {
            if wifiOnlyCompleted {
                Text("Wi-Fi mis à jour !")
                    .font(.title2.bold())
                    .fontDesign(.rounded)
                LiveLedRingPreview(
                    ringColor: CoucouTheme.listenGreenGlyph,
                    centerSymbol: "wifi",
                    caption: "Connectée au réseau « \(selectedWifi) »"
                )
                Text("La boîte est reconnectée et le Bluetooth a été coupé automatiquement. Tous vos contacts et messages sont intacts.")
                    .foregroundStyle(CoucouTheme.inkSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                onboardingOtaCard
                primaryButton("Terminer") {
                    dismiss()
                }
            } else {
                Text("Envoyez votre premier coucou !")
                    .font(.title2.bold())
                    .fontDesign(.rounded)
                Text("Appuyez sur le bouton rouge pour envoyer un petit bonjour à \(boxName). Vous l’entendrez carillonner tout de suite sur la boîte.")
                    .foregroundStyle(CoucouTheme.inkSecondary)
                    .fixedSize(horizontal: false, vertical: true)

                onboardingOtaCard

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
        .task {
            await checkBoxFirmwareInOnboarding()
        }
    }

    @ViewBuilder
    private var onboardingOtaCard: some View {
        let targetBoxID = enrolledRealBoxID ?? store.managedBoxes.first(where: { $0.myPeerNodeIdHex == challenge?.boxNodeIdHex })?.id
        if let boxID = targetBoxID,
           let current = detectedBoxFirmware,
           let latest = latestFirmwareAvailable,
           CoucouAppStore.isVersion(latest, newerThan: current) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 10) {
                    Image(systemName: "arrow.down.circle.fill")
                        .font(.title3)
                        .foregroundStyle(CoucouTheme.talkRedGlyph)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Mise à jour disponible (v\(current) → v\(latest))")
                            .font(.subheadline.weight(.semibold))
                            .fontDesign(.rounded)
                            .foregroundStyle(CoucouTheme.inkPrimary)
                        Text("Votre boîte n’était pas encore sur la dernière version. Lancez la mise à jour maintenant (~15 s).")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }

                if let onboardingOtaMessage {
                    Text(onboardingOtaMessage)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(onboardingOtaError ? CoucouTheme.talkRedGlyph : CoucouTheme.statusOnline)
                        .fixedSize(horizontal: false, vertical: true)
                }

                Button {
                    Task { await runOnboardingOtaUpdate(boxID: boxID) }
                } label: {
                    HStack(spacing: 8) {
                        if isUpdatingOnboardingBox {
                            ProgressView().tint(.white)
                        }
                        Text(isUpdatingOnboardingBox ? "Mise à jour de la boîte…" : "Mettre à jour la boîte maintenant")
                            .font(.subheadline.weight(.semibold))
                            .fontDesign(.rounded)
                    }
                    .foregroundStyle(.white)
                    .frame(maxWidth: .infinity, minHeight: 46)
                    .background(CoucouTheme.bleBlue, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .buttonStyle(.plain)
                .disabled(isUpdatingOnboardingBox)
            }
            .padding(16)
            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(CoucouTheme.hairline, lineWidth: 1)
            )
        } else if let onboardingOtaMessage {
            Text(onboardingOtaMessage)
                .font(.footnote.weight(.medium))
                .foregroundStyle(onboardingOtaError ? CoucouTheme.talkRedGlyph : CoucouTheme.statusOnline)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func checkBoxFirmwareInOnboarding() async {
        let targetBoxID = enrolledRealBoxID ?? store.managedBoxes.first(where: { $0.myPeerNodeIdHex == challenge?.boxNodeIdHex })?.id
        guard let boxID = targetBoxID else { return }
        await store.refreshRealBoxState(boxID: boxID)
        detectedBoxFirmware = store.managedBoxes.first(where: { $0.id == boxID })?.firmwareVersion
        latestFirmwareAvailable = await store.fetchLatestAvailableBoxVersion()
    }

    private func runOnboardingOtaUpdate(boxID: UUID) async {
        isUpdatingOnboardingBox = true
        onboardingOtaError = false
        onboardingOtaMessage = "Téléchargement et vérification de la signature Ed25519…"
        defer { isUpdatingOnboardingBox = false }

        do {
            let res = try await store.triggerBoxOtaUpdate(boxID: boxID)
            onboardingOtaMessage = res.message
            onboardingOtaError = (res.status == .failed)
            if res.status == .updating {
                try? await Task.sleep(for: .seconds(8))
                await store.refreshRealBoxState(boxID: boxID)
                detectedBoxFirmware = store.managedBoxes.first(where: { $0.id == boxID })?.firmwareVersion
                if let fw = detectedBoxFirmware {
                    onboardingOtaMessage = "Boîte mise à jour sur la version v\(fw) ✓"
                    onboardingOtaError = false
                }
            }
        } catch {
            let msg = error.coucouFriendlyMessage
            if msg.lowercased().contains("decode") || msg.lowercased().contains("protocol") {
                onboardingOtaMessage = "Cette boîte tourne sur une ancienne version : laissez-la branchée 5 min et elle se mettra à jour automatiquement."
            } else {
                onboardingOtaMessage = msg
            }
            onboardingOtaError = true
        }
    }

    // MARK: - BLE Discovery & Zero-QR X25519 + 2-Color SAS Handshake

    private func startNearbyBleScan() {
        errorMessage = nil
        discoveredBoxes = []
        isScanningBle = true

        let transport = bleTransport ?? CoreBluetoothOnboardingTransport()
        bleTransport = transport
        transport.startDiscovery(
            onUpdate: { boxes in
                Task { @MainActor in
                    self.discoveredBoxes = boxes
                }
            },
            onError: { err in
                Task { @MainActor in
                    self.isScanningBle = false
                    self.errorMessage = err.localizedDescription
                }
            }
        )
    }

    private func connectAndStartSasHandshake(box: DiscoveredCoucouBox) async {
        guard let transport = bleTransport else { return }
        errorMessage = nil
        isConnecting = true
        isScanningBle = false
        statusText = "Connexion Bluetooth sécurisée à « \(box.name) »…"

        do {
            try await transport.connect(to: box.id)
            let session = try CoucouBleClientSession()

            statusText = "Échange cryptographique X25519 en cours…"
            let reply = try await transport.sendFrame(session.clientHelloBytes())
            let hsChallenge = try session.processServerHello(reply: reply)

            bleSession = session
            challenge = hsChallenge
            if !hsChallenge.boxName.isEmpty {
                boxName = hsChallenge.boxName
            }
            isConnecting = false
            statusText = nil
            step = 2
            beginPollingPhysicalGreenConfirmation()
        } catch {
            isConnecting = false
            statusText = nil
            await transport.disconnect()
            bleTransport = nil
            bleSession = nil
            errorMessage = error.coucouFriendlyMessage
        }
    }

    private func beginPollingPhysicalGreenConfirmation() {
        confirmPollTask?.cancel()
        isWaitingGreenConfirm = true
        statusText = "En attente de l’appui sur le bouton Vert de la boîte…"

        confirmPollTask = Task { @MainActor in
            while !Task.isCancelled {
                guard let session = bleSession, let transport = bleTransport else {
                    isWaitingGreenConfirm = false
                    return
                }
                do {
                    let pollReq = try session.encryptCheckConfirmation()
                    let pollReply = try await transport.sendFrame(pollReq)
                    let status = try session.decryptCheckConfirmation(reply: pollReply)

                    switch status {
                    case .pending:
                        try? await Task.sleep(for: .milliseconds(450))
                    case .accepted:
                        isWaitingGreenConfirm = false
                        await scanWifiAfterConfirmation()
                        return
                    case .rejected(let reason):
                        isWaitingGreenConfirm = false
                        statusText = nil
                        errorMessage = reason
                        await transport.disconnect()
                        bleTransport = nil
                        bleSession = nil
                        challenge = nil
                        step = 1
                        return
                    }
                } catch {
                    if !Task.isCancelled {
                        isWaitingGreenConfirm = false
                        statusText = nil
                        errorMessage = error.coucouFriendlyMessage
                        await transport.disconnect()
                        bleTransport = nil
                        bleSession = nil
                        challenge = nil
                        step = 1
                    }
                    return
                }
            }
        }
    }

    private func scanWifiAfterConfirmation() async {
        guard let session = bleSession, let transport = bleTransport else { return }
        isConnecting = true
        statusText = "Couleurs confirmées ✓ Scan des réseaux Wi-Fi 2,4 GHz…"
        defer {
            isConnecting = false
            statusText = nil
        }
        do {
            let scanReq = try session.encryptScanWifi()
            let scanReply = try await transport.sendFrame(scanReq)
            let scan = try session.decryptWifiScan(reply: scanReply)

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
            errorMessage = error.coucouFriendlyMessage
        }
    }

    private func cancelSasAndReturnToStepOne() async {
        confirmPollTask?.cancel()
        isWaitingGreenConfirm = false
        statusText = nil
        await bleTransport?.disconnect()
        bleTransport = nil
        bleSession = nil
        challenge = nil
        step = 1
    }

    #if DEBUG && targetEnvironment(simulator)
    private func connectToMacSimulator() async {
        errorMessage = nil
        do {
            let st = try await SimBoxBridgeClient.fetchStatus(port: 19420)
            if st.ble_advertising != true {
                errorMessage = "Cliquez d’abord sur « Simuler Rouge + Vert 5 s (BLE) » dans CoucouSimulator.app."
                return
            }
            connectedSimPort = 19420
            boxName = st.box_name
            discoveredNetworks = ["Maison-Famille-2.4G", "Livebox-Salon"]
            selectedWifi = discoveredNetworks[0]
            step = 3
        } catch {
            errorMessage = "CoucouSimulator.app introuvable sur 127.0.0.1:19420 : \(error.localizedDescription)"
        }
    }
    #endif

    // MARK: - Step 3: Encrypted Wi-Fi Configuration over BLE

    private func configureWifiAndProceed() async {
        errorMessage = nil
        let ssid = selectedWifi.trimmingCharacters(in: .whitespacesAndNewlines)

        #if DEBUG && targetEnvironment(simulator)
        if let port = connectedSimPort {
            isConnecting = true
            defer { isConnecting = false }
            do {
                let res = try await SimBoxBridgeClient.enroll(
                    port: port,
                    adminName: ownerName,
                    wifiSsid: ssid,
                    wifiPass: wifiPassword,
                    boxName: boxName
                )
                enrolledPeerNodeIdHex = res.peer_node_id_hex
                boxName = res.box_name
                step = 4
            } catch {
                errorMessage = error.coucouFriendlyMessage
            }
            return
        }
        #endif

        guard let session = bleSession, let transport = bleTransport else {
            errorMessage = "Session Bluetooth interrompue. Revenez à l’étape 1."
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

            if challenge?.hasExistingAdmin == true {
                await finishWifiOnlyReconfiguration()
            } else {
                step = 4
            }
        } catch {
            errorMessage = error.coucouFriendlyMessage
        }
    }

    private func finishWifiOnlyReconfiguration() async {
        if let session = bleSession, let transport = bleTransport {
            if let finReq = try? session.encryptFinishSetup() {
                _ = try? await transport.sendFrame(finReq)
            }
            await transport.disconnect()
        }
        bleTransport = nil
        bleSession = nil
        wifiOnlyCompleted = true
        step = 5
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
            errorMessage = error.coucouFriendlyMessage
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

    private func cleanupAndDismiss() {
        confirmPollTask?.cancel()
        Task { await bleTransport?.disconnect() }
        dismiss()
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

/// Visual 12-LED ring preview showing the exact 2-color SAS split (6 LEDs + 6 LEDs).
private struct SasDuoLedRingPreview: View {
    let leftColor: Color
    let rightColor: Color
    var leftIsWhite: Bool = false
    var rightIsWhite: Bool = false
    let label: String

    var body: some View {
        VStack(spacing: 14) {
            ZStack {
                Circle()
                    .fill(CoucouTheme.surface)
                    .frame(width: 144, height: 144)
                    .shadow(color: .black.opacity(0.06), radius: 10, y: 4)

                ForEach(0..<12, id: \.self) { i in
                    let isRight = i < 6
                    let dotColor = isRight ? rightColor : leftColor
                    let isWhite = isRight ? rightIsWhite : leftIsWhite
                    Circle()
                        .fill(dotColor)
                        .overlay(
                            Circle()
                                .stroke(isWhite ? CoucouTheme.inkTertiary.opacity(0.55) : Color.clear, lineWidth: 1)
                        )
                        .frame(width: 15, height: 15)
                        .shadow(color: (isWhite ? Color.black.opacity(0.12) : dotColor.opacity(0.45)), radius: 4)
                        .offset(y: -54)
                        .rotationEffect(.degrees(Double(i) * 30.0 + 15.0))
                }

                VStack(spacing: 4) {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(leftColor)
                            .overlay(Circle().stroke(leftIsWhite ? CoucouTheme.inkTertiary.opacity(0.55) : Color.clear, lineWidth: 1))
                            .frame(width: 14, height: 14)
                        Circle()
                            .fill(rightColor)
                            .overlay(Circle().stroke(rightIsWhite ? CoucouTheme.inkTertiary.opacity(0.55) : Color.clear, lineWidth: 1))
                            .frame(width: 14, height: 14)
                    }
                    Text(label)
                        .font(.caption.bold())
                        .fontDesign(.rounded)
                        .foregroundStyle(CoucouTheme.inkPrimary)
                        .multilineTextAlignment(.center)
                }
                .frame(width: 82)
            }
            Text("6 LEDs d’une couleur, 6 LEDs de l’autre (peu importe l’orientation)")
                .font(.caption)
                .foregroundStyle(CoucouTheme.inkSecondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
        .background(CoucouTheme.surface.opacity(0.6), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
    }
}
