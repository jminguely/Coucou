import CoreImage.CIFilterBuiltins
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Managed Coucou Box administration screen: volume cap, quiet hours, contacts &
/// 3-step NFC photo card wizard, invite QR/link sheet, and guided Wi-Fi reconfiguration.
struct BoxDetailView: View {
    @Bindable var store: CoucouAppStore
    let boxID: UUID

    @Environment(\.dismiss) private var dismiss
    @State private var selectedContactForNfc: FamilyContactItem?
    @State private var showInviteSheet = false
    @State private var showConnectBoxSheet = false
    @State private var showWifiSheet = false
    @State private var showDeleteConfirm = false
    @State private var showRenameAlert = false
    @State private var draftBoxName = ""
    @State private var latestBoxVersion: String?
    @State private var isUpdatingOta = false
    @State private var otaStatusMessage: String?
    @State private var otaStatusIsError = false
    @State private var lastQuietStart: (Int, Int) = (20, 0)
    @State private var lastQuietEnd: (Int, Int) = (7, 30)
    @State private var notifStatus: (authorized: Bool, label: String) = (true, "Vérification…")
    @State private var bgRefreshStatus: (enabled: Bool, label: String) = (true, "Activée")

    private var box: ManagedCoucouBox? {
        store.managedBoxes.first(where: { $0.id == boxID })
    }

    private var maxVolumeBinding: Binding<Double> {
        Binding(
            get: { box?.maxVolumePct ?? 75 },
            set: { newVal in
                if let idx = store.managedBoxes.firstIndex(where: { $0.id == boxID }) {
                    store.managedBoxes[idx].maxVolumePct = newVal
                }
            }
        )
    }

    private func isQuietEnabled(for box: ManagedCoucouBox) -> Bool {
        (box.quietStartHour * 60 + box.quietStartMinute) != (box.quietEndHour * 60 + box.quietEndMinute)
    }

    private var quietEnabledBinding: Binding<Bool> {
        Binding(
            get: { box.map(isQuietEnabled(for:)) ?? true },
            set: { enabled in
                guard let idx = store.managedBoxes.firstIndex(where: { $0.id == boxID }) else { return }
                if enabled {
                    let s = lastQuietStart
                    let e = lastQuietEnd
                    if s.0 * 60 + s.1 == e.0 * 60 + e.1 {
                        store.managedBoxes[idx].quietStartHour = 20
                        store.managedBoxes[idx].quietStartMinute = 0
                        store.managedBoxes[idx].quietEndHour = 7
                        store.managedBoxes[idx].quietEndMinute = 30
                    } else {
                        store.managedBoxes[idx].quietStartHour = s.0
                        store.managedBoxes[idx].quietStartMinute = s.1
                        store.managedBoxes[idx].quietEndHour = e.0
                        store.managedBoxes[idx].quietEndMinute = e.1
                    }
                } else {
                    let cur = store.managedBoxes[idx]
                    if isQuietEnabled(for: cur) {
                        lastQuietStart = (cur.quietStartHour, cur.quietStartMinute)
                        lastQuietEnd = (cur.quietEndHour, cur.quietEndMinute)
                    }
                    store.managedBoxes[idx].quietStartHour = 0
                    store.managedBoxes[idx].quietStartMinute = 0
                    store.managedBoxes[idx].quietEndHour = 0
                    store.managedBoxes[idx].quietEndMinute = 0
                }
                persistBoxSettings()
            }
        )
    }

    private var quietStartDateBinding: Binding<Date> {
        Binding(
            get: {
                let h = box?.quietStartHour ?? 20
                let m = box?.quietStartMinute ?? 0
                return Calendar.current.date(bySettingHour: h, minute: m, second: 0, of: Date()) ?? Date()
            },
            set: { newDate in
                guard let idx = store.managedBoxes.firstIndex(where: { $0.id == boxID }) else { return }
                let comps = Calendar.current.dateComponents([.hour, .minute], from: newDate)
                let h = comps.hour ?? 20
                let m = comps.minute ?? 0
                store.managedBoxes[idx].quietStartHour = h
                store.managedBoxes[idx].quietStartMinute = m
                if !isQuietEnabled(for: store.managedBoxes[idx]) {
                    let nudged = (h * 60 + m + 30) % (24 * 60)
                    store.managedBoxes[idx].quietEndHour = nudged / 60
                    store.managedBoxes[idx].quietEndMinute = nudged % 60
                }
                lastQuietStart = (store.managedBoxes[idx].quietStartHour, store.managedBoxes[idx].quietStartMinute)
                lastQuietEnd = (store.managedBoxes[idx].quietEndHour, store.managedBoxes[idx].quietEndMinute)
                persistBoxSettings()
            }
        )
    }

    private var quietEndDateBinding: Binding<Date> {
        Binding(
            get: {
                let h = box?.quietEndHour ?? 7
                let m = box?.quietEndMinute ?? 30
                return Calendar.current.date(bySettingHour: h, minute: m, second: 0, of: Date()) ?? Date()
            },
            set: { newDate in
                guard let idx = store.managedBoxes.firstIndex(where: { $0.id == boxID }) else { return }
                let comps = Calendar.current.dateComponents([.hour, .minute], from: newDate)
                let h = comps.hour ?? 7
                let m = comps.minute ?? 30
                store.managedBoxes[idx].quietEndHour = h
                store.managedBoxes[idx].quietEndMinute = m
                if !isQuietEnabled(for: store.managedBoxes[idx]) {
                    let nudged = (h * 60 + m + 30) % (24 * 60)
                    store.managedBoxes[idx].quietEndHour = nudged / 60
                    store.managedBoxes[idx].quietEndMinute = nudged % 60
                }
                lastQuietStart = (store.managedBoxes[idx].quietStartHour, store.managedBoxes[idx].quietStartMinute)
                lastQuietEnd = (store.managedBoxes[idx].quietEndHour, store.managedBoxes[idx].quietEndMinute)
                persistBoxSettings()
            }
        )
    }

    private func persistBoxSettings() {
        guard let box else { return }
        if let port = box.simPort {
            #if DEBUG && targetEnvironment(simulator)
            Task {
                await SimBoxBridgeClient.updateSettings(
                    port: port,
                    maxVolumePct: Int(box.maxVolumePct),
                    quietStartMin: box.quietStartHour * 60 + box.quietStartMinute,
                    quietEndMin: box.quietEndHour * 60 + box.quietEndMinute
                )
            }
            #else
            _ = port
            #endif
        } else {
            Task { await store.saveRealBoxSettings(boxID: boxID) }
        }
    }

    var body: some View {
        Group {
            if let box {
                List {
                    Section {
                        HStack(spacing: 14) {
                            CoucouHaloAvatar(name: box.name, color: .ciel, size: 54)
                            VStack(alignment: .leading, spacing: 4) {
                                Text(box.name)
                                    .font(.title3.bold())
                                    .fontDesign(.rounded)
                                    .foregroundStyle(CoucouTheme.inkPrimary)
                                Label(
                                    box.isOnline ? "Connectée • \(box.wifiSsid)" : "Hors ligne",
                                    systemImage: box.isOnline ? "checkmark.circle.fill" : "wifi.slash"
                                )
                                .font(.footnote)
                                .foregroundStyle(box.isOnline ? CoucouTheme.statusOnline : CoucouTheme.statusOffline)
                            }
                            Spacer(minLength: 0)
                            Button {
                                draftBoxName = box.name
                                showRenameAlert = true
                            } label: {
                                Image(systemName: "pencil.circle.fill")
                                    .font(.title2)
                                    .foregroundStyle(CoucouTheme.inkSecondary)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Renommer cette boîte")
                        }
                        .padding(.vertical, 6)
                    }
                    .listRowBackground(CoucouTheme.surface)

                    Section("Contacts et cartes photo NFC") {
                        ForEach(box.contacts) { contact in
                            Button {
                                selectedContactForNfc = contact
                            } label: {
                                HStack(spacing: 12) {
                                    CoucouHaloAvatar(
                                        name: contact.name,
                                        color: contact.color,
                                        secondaryColor: contact.secondaryColor,
                                        size: 42
                                    )
                                    VStack(alignment: .leading, spacing: 2) {
                                        HStack(spacing: 6) {
                                            Text(contact.name)
                                                .font(.headline)
                                                .fontDesign(.rounded)
                                                .foregroundStyle(CoucouTheme.inkPrimary)
                                            if contact.isBox {
                                                Image(systemName: "radio.fill")
                                                    .font(.caption.weight(.semibold))
                                                    .foregroundStyle(CoucouTheme.inkSecondary)
                                                    .accessibilityLabel("Boîte Coucou")
                                            }
                                        }
                                        Text(
                                            contact.hasNfcCard
                                                ? "\(contact.isBox ? "Boîte • " : "")Carte photo prête • \(contact.colorDisplayLabel)"
                                                : "\(contact.isBox ? "Boîte • " : "")Toucher pour associer une carte photo"
                                        )
                                        .font(.footnote)
                                        .foregroundStyle(contact.hasNfcCard ? CoucouTheme.inkSecondary : CoucouTheme.statusOffline)
                                    }
                                    Spacer()
                                    Image(systemName: contact.hasNfcCard ? "checkmark.circle.fill" : "plus.circle.fill")
                                        .foregroundStyle(contact.hasNfcCard ? CoucouTheme.statusOnline : CoucouTheme.talkRedGlyph)
                                }
                                .padding(.vertical, 4)
                            }
                            .listRowBackground(CoucouTheme.surface)
                        }

                        Button {
                            showInviteSheet = true
                        } label: {
                            Label("Inviter un proche ou un autre parent", systemImage: "person.badge.plus")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                        }
                        .listRowBackground(CoucouTheme.surface)

                        Button {
                            showConnectBoxSheet = true
                        } label: {
                            Label("Connecter une autre boîte Coucou", systemImage: "radio.fill")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(CoucouTheme.listenGreenGlyph)
                        }
                        .listRowBackground(CoucouTheme.surface)
                    }

                    Section {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text("Volume maximum")
                                    .foregroundStyle(CoucouTheme.inkPrimary)
                                Spacer()
                                Text("\(Int(box.maxVolumePct)) %")
                                    .font(.subheadline.weight(.semibold).monospacedDigit())
                                    .foregroundStyle(CoucouTheme.inkSecondary)
                            }
                            Slider(value: maxVolumeBinding, in: 20...100, step: 5) { editing in
                                if !editing {
                                    persistBoxSettings()
                                }
                            }
                            .tint(CoucouTheme.listenGreenFill)
                        }
                        .listRowBackground(CoucouTheme.surface)

                        Toggle(isOn: quietEnabledBinding) {
                            Label("Heures calmes", systemImage: "moon.fill")
                                .foregroundStyle(CoucouTheme.statusQuiet)
                        }
                        .tint(CoucouTheme.statusQuiet)
                        .listRowBackground(CoucouTheme.surface)

                        if isQuietEnabled(for: box) {
                            DatePicker(
                                "Début (extinction)",
                                selection: quietStartDateBinding,
                                displayedComponents: .hourAndMinute
                            )
                            .foregroundStyle(CoucouTheme.inkPrimary)
                            .listRowBackground(CoucouTheme.surface)

                            DatePicker(
                                "Fin (réveil)",
                                selection: quietEndDateBinding,
                                displayedComponents: .hourAndMinute
                            )
                            .foregroundStyle(CoucouTheme.inkPrimary)
                            .listRowBackground(CoucouTheme.surface)
                        }
                    } header: {
                        Text("Volume et heures calmes")
                    } footer: {
                        Text("Pendant les heures calmes, l’anneau LED reste complètement éteint et les nouveaux messages attendent le matin sans sonner.")
                    }

                    Section("Connexion") {
                        Button {
                            showWifiSheet = true
                        } label: {
                            Label("Changer de réseau Wi-Fi", systemImage: "wifi")
                                .foregroundStyle(CoucouTheme.inkPrimary)
                        }
                        .listRowBackground(CoucouTheme.surface)
                    }

                    Section("Logiciel & mises à jour") {
                        HStack {
                            Label("Version de la boîte", systemImage: "cpu")
                                .foregroundStyle(CoucouTheme.inkPrimary)
                            Spacer()
                            if let fw = box.firmwareVersion,
                               let latest = latestBoxVersion,
                               CoucouAppStore.isVersion(latest, newerThan: fw) {
                                Text("v\(fw) → v\(latest)")
                                    .font(.caption.bold().monospaced())
                                    .foregroundStyle(.white)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .background(CoucouTheme.talkRedFill, in: Capsule())
                            } else {
                                Text(box.firmwareVersion.map { "v\($0)" } ?? "Inconnue")
                                    .font(.subheadline.monospaced())
                                    .foregroundStyle(CoucouTheme.inkSecondary)
                            }
                        }
                        .listRowBackground(CoucouTheme.surface)

                        if box.simPort == nil {
                            Button {
                                Task { await runManualOtaUpdate(boxName: box.name) }
                            } label: {
                                HStack(spacing: 10) {
                                    if isUpdatingOta {
                                        ProgressView()
                                            .controlSize(.small)
                                    } else {
                                        Image(systemName: "arrow.down.circle.fill")
                                            .foregroundStyle(CoucouTheme.talkRedGlyph)
                                    }
                                    let hasNewer = box.firmwareVersion.flatMap { fw in
                                        latestBoxVersion.map { CoucouAppStore.isVersion($0, newerThan: fw) }
                                    } ?? false
                                    Text(
                                        isUpdatingOta
                                            ? "Téléchargement et vérification…"
                                            : (hasNewer && latestBoxVersion != nil
                                               ? "Installer la mise à jour v\(latestBoxVersion!)"
                                               : "Rechercher et installer une mise à jour")
                                    )
                                    .font(.body.weight(.semibold))
                                    .foregroundStyle(isUpdatingOta ? CoucouTheme.inkSecondary : CoucouTheme.talkRedGlyph)
                                }
                            }
                            .disabled(isUpdatingOta)
                            .listRowBackground(CoucouTheme.surface)

                            if let otaStatusMessage {
                                Text(otaStatusMessage)
                                    .font(.footnote)
                                    .foregroundStyle(otaStatusIsError ? CoucouTheme.talkRedGlyph : CoucouTheme.statusOnline)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .listRowBackground(CoucouTheme.surface)
                            }
                        }

                        HStack {
                            Label("Version de l’app", systemImage: "iphone")
                                .foregroundStyle(CoucouTheme.inkPrimary)
                            Spacer()
                            Text(store.appVersionLabel)
                                .font(.subheadline.monospaced())
                                .foregroundStyle(CoucouTheme.inkSecondary)
                        }
                        .listRowBackground(CoucouTheme.surface)

                        HStack {
                            Label("Mises à jour automatiques", systemImage: "checkmark.shield.fill")
                                .foregroundStyle(CoucouTheme.statusOnline)
                            Spacer()
                            Text("OTA Ed25519")
                                .font(.caption.monospaced())
                                .foregroundStyle(CoucouTheme.inkTertiary)
                        }
                        .listRowBackground(CoucouTheme.surface)

                        if let mic = box.micStatus, !mic.isEmpty {
                            let micOk = mic.lowercased().hasPrefix("actif")
                            HStack(alignment: .top, spacing: 10) {
                                Label("Micro USB", systemImage: micOk ? "mic.fill" : "mic.slash.fill")
                                    .foregroundStyle(micOk ? CoucouTheme.statusOnline : CoucouTheme.statusOffline)
                                Spacer(minLength: 8)
                                Text(mic)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(CoucouTheme.inkSecondary)
                                    .multilineTextAlignment(.trailing)
                            }
                            .listRowBackground(CoucouTheme.surface)
                        }
                    }

                    Section {
                        HStack {
                            Label("Notifications iOS", systemImage: notifStatus.authorized ? "bell.badge.fill" : "bell.slash.fill")
                                .foregroundStyle(notifStatus.authorized ? CoucouTheme.statusOnline : CoucouTheme.talkRedGlyph)
                            Spacer()
                            Text(notifStatus.label)
                                .font(.caption)
                                .foregroundStyle(notifStatus.authorized ? CoucouTheme.inkSecondary : CoucouTheme.talkRedGlyph)
                        }
                        .listRowBackground(CoucouTheme.surface)

                        HStack {
                            Label("Actualisation arrière-plan", systemImage: bgRefreshStatus.enabled ? "arrow.triangle.2.circlepath" : "exclamationmark.triangle.fill")
                                .foregroundStyle(bgRefreshStatus.enabled ? CoucouTheme.statusOnline : CoucouTheme.talkRedGlyph)
                            Spacer()
                            Text(bgRefreshStatus.label)
                                .font(.caption)
                                .foregroundStyle(bgRefreshStatus.enabled ? CoucouTheme.inkSecondary : CoucouTheme.talkRedGlyph)
                        }
                        .listRowBackground(CoucouTheme.surface)

                        HStack(alignment: .top, spacing: 10) {
                            Label("Dernier réveil iOS", systemImage: "clock.arrow.circlepath")
                                .foregroundStyle(CoucouTheme.inkPrimary)
                            Spacer(minLength: 8)
                            VStack(alignment: .trailing, spacing: 2) {
                                if let lastDate = CoucouNotificationManager.shared.lastBackgroundRefreshDate {
                                    Text(lastDate, style: .relative)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(CoucouTheme.inkPrimary)
                                    let summary = CoucouNotificationManager.shared.lastBackgroundRefreshSummary ?? "OK"
                                    let count = CoucouNotificationManager.shared.backgroundRefreshCount
                                    Text("\(summary) • \(count) réveil\(count > 1 ? "s" : "")")
                                        .font(.caption2.monospacedDigit())
                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                        .multilineTextAlignment(.trailing)
                                } else {
                                    Text("En attente du 1er réveil")
                                        .font(.caption)
                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                    if let err = CoucouNotificationManager.shared.lastScheduleError {
                                        Text(err)
                                            .font(.caption2)
                                            .foregroundStyle(CoucouTheme.talkRedGlyph)
                                            .multilineTextAlignment(.trailing)
                                    }
                                }
                            }
                        }
                        .listRowBackground(CoucouTheme.surface)

                        if !notifStatus.authorized || !bgRefreshStatus.enabled {
                            #if canImport(UIKit)
                            Button {
                                if let url = URL(string: UIApplication.openSettingsURLString) {
                                    UIApplication.shared.open(url)
                                }
                            } label: {
                                Label("Ouvrir les réglages iPhone de Coucou", systemImage: "gear")
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(CoucouTheme.talkRedGlyph)
                            }
                            .listRowBackground(CoucouTheme.surface)
                            #endif
                        }
                    } header: {
                        Text("Notifications (sans serveur)")
                    } footer: {
                        Text("En mode 100 % sans serveur, iOS choisit lui-même quand réveiller Coucou en arrière-plan pour vérifier les nouveaux messages.")
                    }

                    Section {
                        Button(role: .destructive) {
                            showDeleteConfirm = true
                        } label: {
                            Label("Supprimer cette boîte de l’app", systemImage: "trash")
                        }
                        .listRowBackground(CoucouTheme.surface)
                    } footer: {
                        Text("Retire cette boîte et sa conversation locale de votre téléphone.")
                    }
                }
                .scrollContentBackground(.hidden)
                .background(CoucouTheme.canvas)
                .alert("Renommer la boîte", isPresented: $showRenameAlert) {
                    TextField("Ex. Boîte de Léo", text: $draftBoxName)
                    Button("Enregistrer") {
                        let nameToSave = draftBoxName
                        Task { _ = await store.renameBox(boxID: boxID, newName: nameToSave) }
                    }
                    Button("Annuler", role: .cancel) {}
                } message: {
                    Text("Ce nom sera synchronisé avec la boîte et affiché dans vos conversations.")
                }
                .confirmationDialog(
                    "Supprimer « \(box.name) » ?",
                    isPresented: $showDeleteConfirm,
                    titleVisibility: .visible
                ) {
                    Button("Supprimer", role: .destructive) {
                        dismiss()
                        store.removeBox(boxID: boxID)
                    }
                    Button("Annuler", role: .cancel) {}
                } message: {
                    Text("Vous pourrez la ré-appairer à tout moment avec un nouveau lien ou QR d’invitation.")
                }
                .sheet(item: $selectedContactForNfc) { contact in
                    NfcCardPairingSheet(
                        store: store,
                        boxID: boxID,
                        boxName: box.name,
                        simPort: box.simPort,
                        contact: contact
                    ) { chosenColor, chosenSecondary, cardUid in
                        store.pairNfcCard(
                            boxID: boxID,
                            contactID: contact.id,
                            color: chosenColor,
                            secondaryColor: chosenSecondary,
                            cardUid: cardUid
                        )
                        Task {
                            if box.simPort != nil {
                                await store.syncSimulatedBoxes()
                            } else {
                                await store.refreshRealBoxState(boxID: boxID)
                            }
                        }
                    }
                }
                .refreshable {
                    notifStatus = await CoucouNotificationManager.shared.fetchNotificationStatus()
                    bgRefreshStatus = CoucouNotificationManager.shared.backgroundRefreshStatus()
                    if box.simPort != nil {
                        await store.syncSimulatedBoxes()
                    } else {
                        await store.refreshRealBoxState(boxID: boxID)
                    }
                }
                .task {
                    notifStatus = await CoucouNotificationManager.shared.fetchNotificationStatus()
                    bgRefreshStatus = CoucouNotificationManager.shared.backgroundRefreshStatus()
                    if box.simPort != nil {
                        await store.syncSimulatedBoxes()
                    } else {
                        await store.refreshRealBoxState(boxID: boxID)
                        latestBoxVersion = await store.fetchLatestAvailableBoxVersion()
                    }
                }
                .sheet(isPresented: $showInviteSheet) {
                    InviteRelativeSheet(store: store, boxID: boxID, boxName: box.name, isSimulated: box.simPort != nil)
                }
                .sheet(isPresented: $showConnectBoxSheet) {
                    ConnectRemoteBoxSheet(store: store, boxID: boxID, boxName: box.name)
                }
                .sheet(isPresented: $showWifiSheet) {
                    ChangeWifiSheet(boxName: box.name)
                }
            } else {
                CoucouTheme.canvas.ignoresSafeArea()
            }
        }
        .navigationTitle(box?.name ?? "Boîte")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func runManualOtaUpdate(boxName: String) async {
        isUpdatingOta = true
        otaStatusIsError = false
        otaStatusMessage = "Connexion à \(boxName) pour vérifier la dernière version…"
        defer { isUpdatingOta = false }

        do {
            let res = try await store.triggerBoxOtaUpdate(boxID: boxID)
            otaStatusMessage = res.message
            otaStatusIsError = (res.status == .failed)
            if res.status == .updating {
                // Wait briefly for systemd to boot into the newly staged A/B slot, then refresh version!
                try? await Task.sleep(for: .seconds(8))
                await store.refreshRealBoxState(boxID: boxID)
                latestBoxVersion = await store.fetchLatestAvailableBoxVersion()
                if let fw = store.managedBoxes.first(where: { $0.id == boxID })?.firmwareVersion {
                    otaStatusMessage = "\(boxName) a redémarré sur la version v\(fw) ✓"
                    otaStatusIsError = false
                }
            }
        } catch {
            let msg = error.coucouFriendlyMessage
            if msg.lowercased().contains("decode") || msg.lowercased().contains("protocol") {
                otaStatusMessage = "Cette boîte tourne sur une ancienne version qui ne supporte pas encore la mise à jour forcée. Laissez-la branchée 5 min : elle se mettra à jour automatiquement."
            } else {
                otaStatusMessage = msg
            }
            otaStatusIsError = true
        }
    }
}

/// 3-step NFC photo card wizard (`PRODUCT.md` Journey 4):
/// 1) Record spoken name -> 2) Pick 1 of 8 calibrated LED colors -> 3) Place blank card on box.
private struct NfcCardPairingSheet: View {
    @Bindable var store: CoucouAppStore
    let boxID: UUID
    let boxName: String
    let simPort: Int?
    let contact: FamilyContactItem
    let onPaired: (CoucouContactColor, CoucouContactColor?, String?) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var step = 1
    @State private var isRecordingLabel = false
    @State private var recordedLabelPcm: [Int16] = []
    @State private var selectedColor: CoucouContactColor
    @State private var selectedSecondaryColor: CoucouContactColor?
    @State private var waitingForBoxCard = false
    @State private var pairingError: String?

    init(
        store: CoucouAppStore,
        boxID: UUID,
        boxName: String,
        simPort: Int?,
        contact: FamilyContactItem,
        onPaired: @escaping (CoucouContactColor, CoucouContactColor?, String?) -> Void
    ) {
        self.store = store
        self.boxID = boxID
        self.boxName = boxName
        self.simPort = simPort
        self.contact = contact
        self.onPaired = onPaired
        self._selectedColor = State(initialValue: contact.color)
        self._selectedSecondaryColor = State(initialValue: contact.secondaryColor)
    }

    private var colorPreviewCaption: String {
        if let sec = selectedSecondaryColor, sec != selectedColor {
            return "Duotone en direct sur \(boxName) : \(selectedColor.frenchName) & \(sec.frenchName)"
        }
        return "Couleur unie en direct sur \(boxName) : \(selectedColor.frenchName)"
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 24) {
                if step == 1 {
                    Text("Enregistrer le prénom vocal")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text("La boîte prononcera votre voix quand l’enfant posera la carte photo de \(contact.name).")
                        .foregroundStyle(CoucouTheme.inkSecondary)

                    HStack(spacing: 12) {
                        Button {
                            if !isRecordingLabel {
                                isRecordingLabel = true
                                Task { _ = await IOSVoiceAudioEngine.shared.startRecording() }
                            } else {
                                isRecordingLabel = false
                                let pcm = IOSVoiceAudioEngine.shared.stopRecording()
                                recordedLabelPcm = pcm.isEmpty ? [100, -100, 100] : pcm
                            }
                        } label: {
                            Label(
                                isRecordingLabel ? "Arrêter l’enregistrement" : (recordedLabelPcm.isEmpty ? "Dire « \(contact.name) »" : "Réenregistrer"),
                                systemImage: isRecordingLabel ? "stop.fill" : "mic.fill"
                            )
                            .font(.headline)
                            .foregroundStyle(.white)
                            .frame(maxWidth: .infinity, minHeight: 54)
                            .background(CoucouTheme.talkRedFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                        }
                        .buttonStyle(.plain)

                        if !recordedLabelPcm.isEmpty && !isRecordingLabel {
                            Button {
                                IOSVoiceAudioEngine.shared.play(pcm: recordedLabelPcm)
                            } label: {
                                Image(systemName: "play.fill")
                                    .font(.headline)
                                    .foregroundStyle(.white)
                                    .frame(width: 54, height: 54)
                                    .background(CoucouTheme.listenGreenFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Réécouter le prénom enregistré")
                        }
                    }

                    Spacer()

                    Button("Continuer") { step = 2 }
                        .buttonStyle(.borderedProminent)
                        .tint(CoucouTheme.talkRedFill)
                        .controlSize(.large)
                        .frame(maxWidth: .infinity)
                        .disabled(recordedLabelPcm.isEmpty || isRecordingLabel)
                } else if step == 2 {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 18) {
                            Text("Couleur(s) de la carte NFC")
                                .font(.title2.bold())
                                .fontDesign(.rounded)

                            LiveLedRingPreview(
                                ringColor: selectedColor.uiColor,
                                secondaryRingColor: selectedSecondaryColor?.uiColor,
                                primaryNeedsStroke: selectedColor == .neige,
                                secondaryNeedsStroke: selectedSecondaryColor == .neige,
                                centerSymbol: "sparkles",
                                caption: colorPreviewCaption
                            )

                            VStack(alignment: .leading, spacing: 10) {
                                Text("Couleur principale")
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(CoucouTheme.inkPrimary)

                                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 10), count: 4), spacing: 12) {
                                    ForEach(CoucouContactColor.allCases) { color in
                                        colorSwatchButton(
                                            color: color,
                                            isSelected: selectedColor == color
                                        ) {
                                            selectedColor = color
                                            if selectedSecondaryColor == color {
                                                selectedSecondaryColor = nil
                                            }
                                            triggerLiveLedPreview()
                                        }
                                    }
                                }
                            }

                            VStack(alignment: .leading, spacing: 10) {
                                HStack {
                                    Text("2e couleur (Duotone — optionnel)")
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(CoucouTheme.inkPrimary)
                                    Spacer()
                                    if selectedSecondaryColor != nil {
                                        Button("Uni") {
                                            selectedSecondaryColor = nil
                                            triggerLiveLedPreview()
                                        }
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(CoucouTheme.talkRedGlyph)
                                    }
                                }

                                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 10), count: 4), spacing: 12) {
                                    Button {
                                        selectedSecondaryColor = nil
                                        triggerLiveLedPreview()
                                    } label: {
                                        VStack(spacing: 6) {
                                            Circle()
                                                .fill(CoucouTheme.surfaceSubtle)
                                                .frame(width: 38, height: 38)
                                                .overlay(
                                                    Image(systemName: "circle.slash")
                                                        .font(.subheadline.weight(.semibold))
                                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                                )
                                                .overlay(
                                                    Circle()
                                                        .stroke(CoucouTheme.inkPrimary, lineWidth: selectedSecondaryColor == nil ? 2.5 : 0)
                                                        .padding(-3)
                                                )
                                            Text("Uni")
                                                .font(.caption2)
                                                .foregroundStyle(CoucouTheme.inkSecondary)
                                        }
                                    }
                                    .buttonStyle(.plain)

                                    ForEach(CoucouContactColor.allCases.filter { $0 != selectedColor }) { color in
                                        colorSwatchButton(
                                            color: color,
                                            isSelected: selectedSecondaryColor == color
                                        ) {
                                            selectedSecondaryColor = color
                                            triggerLiveLedPreview()
                                        }
                                    }
                                }
                            }

                            Button("Passer à la carte NFC") {
                                step = 3
                                Task { await startLiveBoxPairingAndPoll() }
                            }
                            .buttonStyle(.borderedProminent)
                            .tint(CoucouTheme.talkRedFill)
                            .controlSize(.large)
                            .frame(maxWidth: .infinity)
                            .padding(.top, 6)
                        }
                    }
                } else {
                    Text("Poser la carte sur la boîte")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text(
                        simPort != nil
                        ? "Dans CoucouSimulator.app (sur votre Mac), cliquez maintenant sur le bouton « Poser une carte vierge » qui vient d’apparaître sous l’anneau LED."
                        : "Posez une carte NFC vierge sur \(boxName). Dès qu’elle émet un carillon et dit « \(contact.name) ! », c’est prêt."
                    )
                    .foregroundStyle(CoucouTheme.inkSecondary)

                    LiveLedRingPreview(
                        ringColor: selectedColor.uiColor,
                        secondaryRingColor: selectedSecondaryColor?.uiColor,
                        primaryNeedsStroke: selectedColor == .neige,
                        secondaryNeedsStroke: selectedSecondaryColor == .neige,
                        centerSymbol: "wave.3.up",
                        caption: waitingForBoxCard ? "Boîte prête — posez la carte sur l’anneau lumineux…" : "Activation du lecteur NFC sur la boîte…"
                    )

                    if let pairingError {
                        Text(pairingError)
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.talkRedGlyph)
                    }

                    Spacer()
                }
            }
            .padding(24)
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Fermer") {
                        if simPort == nil {
                            Task { await store.cancelRealNfcPairing(boxID: boxID) }
                        }
                        dismiss()
                    }
                }
            }
        }
    }

    private func colorSwatchButton(
        color: CoucouContactColor,
        isSelected: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            VStack(spacing: 6) {
                Circle()
                    .fill(color.uiColor)
                    .frame(width: 38, height: 38)
                    .overlay(
                        Circle()
                            .stroke(color == .neige ? CoucouTheme.inkTertiary.opacity(0.5) : Color.clear, lineWidth: 1)
                    )
                    .overlay(
                        Circle()
                            .stroke(CoucouTheme.inkPrimary, lineWidth: isSelected ? 2.5 : 0)
                            .padding(-3)
                    )
                Text(color.frenchName)
                    .font(.caption2)
                    .foregroundStyle(CoucouTheme.inkSecondary)
            }
        }
        .buttonStyle(.plain)
    }

    private func triggerLiveLedPreview() {
        if let port = simPort {
            #if DEBUG && targetEnvironment(simulator)
            Task { await SimBoxBridgeClient.previewLed(port: port, colorId: selectedColor.rawValue) }
            #else
            _ = port
            #endif
        } else {
            Task {
                await store.previewRealBoxLed(
                    boxID: boxID,
                    color: selectedColor,
                    secondaryColor: selectedSecondaryColor
                )
            }
        }
    }

    private func startLiveBoxPairingAndPoll() async {
        pairingError = nil
        guard let peerHex = contact.peerNodeIdHex else { return }

        #if DEBUG && targetEnvironment(simulator)
        if let port = simPort {
            waitingForBoxCard = true
            try? await SimBoxBridgeClient.startNfcPairing(
                port: port,
                peerNodeIdHex: peerHex,
                colorId: selectedColor.rawValue
            )
            for _ in 0..<45 {
                try? await Task.sleep(for: .milliseconds(750))
                if let status = try? await SimBoxBridgeClient.fetchStatus(port: port),
                   let peer = status.peers.first(where: { $0.node_id_hex == peerHex }),
                   let uid = peer.card_uid {
                    onPaired(selectedColor, selectedSecondaryColor, uid)
                    dismiss()
                    return
                }
            }
            waitingForBoxCard = false
            return
        }
        #endif

        // Physical Raspberry Pi 3B over real `iroh` AdminCommand!
        let previousUid = contact.cardUid
        do {
            try await store.updateContactAndStartRealNfcPairing(
                boxID: boxID,
                peerNodeIdHex: peerHex,
                displayName: contact.name,
                color: selectedColor,
                secondaryColor: selectedSecondaryColor,
                spokenPcm: recordedLabelPcm
            )
            waitingForBoxCard = true
            for _ in 0..<35 {
                try? await Task.sleep(for: .milliseconds(900))
                await store.refreshRealBoxState(boxID: boxID)
                if let updatedBox = store.managedBoxes.first(where: { $0.id == boxID }),
                   let updatedPeer = updatedBox.contacts.first(where: { $0.peerNodeIdHex == peerHex }),
                   let newUid = updatedPeer.cardUid,
                   (previousUid == nil || newUid != previousUid) {
                    onPaired(selectedColor, selectedSecondaryColor, newUid)
                    dismiss()
                    return
                }
            }
            waitingForBoxCard = false
            pairingError = "Délai écoulé (30 s). Fermez et réessayez en posant la carte sur l’anneau."
        } catch {
            waitingForBoxCard = false
            pairingError = error.coucouFriendlyMessage
        }
    }
}

private struct InviteRelativeSheet: View {
    @Bindable var store: CoucouAppStore
    let boxID: UUID
    let boxName: String
    let isSimulated: Bool
    @Environment(\.dismiss) private var dismiss
    @State private var isCoParent = false
    @State private var inviteURI: String?
    @State private var isLoading = false
    @State private var errorMessage: String?

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 20) {
                Text("Inviter pour \(boxName)")
                    .font(.title2.bold())
                    .fontDesign(.rounded)

                Picker("Rôle", selection: $isCoParent) {
                    Text("Un proche (vocaux)").tag(false)
                    Text("Un autre parent").tag(true)
                }
                .pickerStyle(.segmented)
                .onChange(of: isCoParent) { _, _ in
                    Task { await generateInvite() }
                }

                Text(
                    isCoParent
                    ? "Un autre parent peut aussi gérer le Wi-Fi, le volume, les heures calmes et les cartes NFC."
                    : "Idéal pour Mamie, Tonton ou la boîte d’un cousin : uniquement pour échanger des vocaux."
                )
                .font(.subheadline)
                .foregroundStyle(CoucouTheme.inkSecondary)

                VStack(spacing: 14) {
                    if isLoading {
                        VStack(spacing: 10) {
                            ProgressView()
                                .controlSize(.large)
                            Text("Connexion à \(boxName)…")
                                .font(.footnote)
                                .foregroundStyle(CoucouTheme.inkSecondary)
                        }
                        .frame(minHeight: 170)
                    } else if let uri = inviteURI, let qrImg = Self.generateQRImage(from: uri) {
                        Image(uiImage: qrImg)
                            .interpolation(.none)
                            .resizable()
                            .scaledToFit()
                            .frame(width: 180, height: 180)
                        Text("Invitation à usage unique valable 24 h")
                            .font(.caption)
                            .foregroundStyle(CoucouTheme.inkTertiary)
                            .multilineTextAlignment(.center)
                    } else {
                        VStack(spacing: 12) {
                            Image(systemName: "powerplug.fill")
                                .font(.title)
                                .foregroundStyle(CoucouTheme.statusOffline)
                                .frame(width: 56, height: 56)
                                .background(CoucouTheme.statusOffline.opacity(0.14), in: Circle())
                            Text("\(boxName) est éteinte ou hors ligne")
                                .font(.headline)
                                .fontDesign(.rounded)
                                .foregroundStyle(CoucouTheme.inkPrimary)
                                .multilineTextAlignment(.center)
                            Text(errorMessage ?? "Par sécurité (zéro serveur cloud), la boîte doit être branchée sur secteur et connectée au Wi-Fi pour signer une nouvelle invitation.")
                                .font(.footnote)
                                .foregroundStyle(CoucouTheme.inkSecondary)
                                .multilineTextAlignment(.center)
                                .fixedSize(horizontal: false, vertical: true)
                            Button {
                                Task { await generateInvite() }
                            } label: {
                                Label("Réessayer", systemImage: "arrow.clockwise")
                                    .font(.subheadline.weight(.semibold))
                                    .padding(.horizontal, 20)
                                    .padding(.vertical, 10)
                            }
                            .buttonStyle(.borderedProminent)
                            .tint(CoucouTheme.talkRedFill)
                            .padding(.top, 4)
                        }
                        .padding(.vertical, 8)
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(24)
                .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(CoucouTheme.hairline))

                if let uri = inviteURI {
                    ShareLink(item: uri) {
                        Label("Partager le lien d’invitation", systemImage: "square.and.arrow.up")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(CoucouTheme.talkRedFill)
                    .controlSize(.large)
                }

                Spacer()
            }
            .padding(24)
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Fermer") { dismiss() }
                }
            }
            .task {
                await generateInvite()
            }
        }
    }

    private func generateInvite() async {
        errorMessage = nil
        if isSimulated {
            inviteURI = "coucou://invite/v1?p=demo-invite"
            return
        }
        isLoading = true
        inviteURI = nil
        defer { isLoading = false }
        do {
            inviteURI = try await store.createRealInvite(boxID: boxID, isAdmin: isCoParent)
        } catch {
            errorMessage = error.coucouFriendlyMessage
        }
    }

    private static func generateQRImage(from text: String) -> UIImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 8, y: 8))
        let ctx = CIContext()
        guard let cgImage = ctx.createCGImage(scaled, from: scaled.extent) else { return nil }
        return UIImage(cgImage: cgImage)
    }
}

/// Connects this managed Coucou box directly to another Coucou box over `iroh` P2P
/// so children can send voices directly from box to box with a dedicated NFC photo card.
private struct ConnectRemoteBoxSheet: View {
    @Bindable var store: CoucouAppStore
    let boxID: UUID
    let boxName: String
    @Environment(\.dismiss) private var dismiss
    @State private var inviteLink = ""
    @State private var showCameraScanner = false
    @State private var isConnecting = false
    @State private var errorMessage: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    Text("Connecter une autre boîte")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                        .foregroundStyle(CoucouTheme.inkPrimary)

                    Text("Sur le téléphone de l’autre boîte (ex. un cousin ou les grands-parents), ouvrez ses Réglages → « Inviter un proche » puis scannez son QR code ou collez le lien ici.")
                        .font(.subheadline)
                        .foregroundStyle(CoucouTheme.inkSecondary)
                        .fixedSize(horizontal: false, vertical: true)

                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: "powerplug.fill")
                            .foregroundStyle(CoucouTheme.listenGreenGlyph)
                            .padding(.top, 2)
                        Text("Les deux boîtes doivent être branchées sur secteur pendant la connexion. Une fois reliées, vous pourrez leur associer une carte photo NFC.")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(14)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(CoucouTheme.hairline))

                    if let errorMessage {
                        Text(errorMessage)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(CoucouTheme.talkRedGlyph)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(12)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(CoucouTheme.talkRedFill.opacity(0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }

                    HStack(spacing: 10) {
                        Button {
                            showCameraScanner = true
                        } label: {
                            Label("Scanner QR", systemImage: "qrcode.viewfinder")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.white)
                                .frame(maxWidth: .infinity, minHeight: 48)
                                .background(CoucouTheme.bleBlue, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        }
                        .buttonStyle(.plain)

                        Button {
                            if let clip = UIPasteboard.general.string {
                                inviteLink = clip
                                errorMessage = nil
                            }
                        } label: {
                            Label("Coller le lien", systemImage: "doc.on.clipboard")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(CoucouTheme.inkPrimary)
                                .frame(maxWidth: .infinity, minHeight: 48)
                                .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(CoucouTheme.hairline))
                        }
                        .buttonStyle(.plain)
                    }

                    TextField("coucou://invite/v1?p=…&addr=…", text: $inviteLink)
                        .font(.caption.monospaced())
                        .padding(14)
                        .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(CoucouTheme.hairline))

                    Button {
                        Task { await connect() }
                    } label: {
                        HStack(spacing: 8) {
                            if isConnecting { ProgressView().tint(.white) }
                            Text(isConnecting ? "Connexion de \(boxName)…" : "Connecter les deux boîtes")
                                .font(.headline)
                                .fontDesign(.rounded)
                        }
                        .foregroundStyle(.white)
                        .frame(maxWidth: .infinity, minHeight: 54)
                        .background(CoucouTheme.listenGreenFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .disabled(inviteLink.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isConnecting)
                    .padding(.top, 8)
                }
                .padding(24)
            }
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Fermer") { dismiss() }
                }
            }
            .sheet(isPresented: $showCameraScanner) {
                QRCodeScannerSheet(
                    title: "QR de l’autre boîte",
                    subtitle: "Scannez l’invitation générée par l’autre boîte Coucou.",
                    expectedPrefix: "coucou://invite/v1?"
                ) { scanned in
                    inviteLink = scanned
                    errorMessage = nil
                }
            }
        }
    }

    private func connect() async {
        errorMessage = nil
        isConnecting = true
        defer { isConnecting = false }
        do {
            _ = try await store.connectRemoteBox(boxID: boxID, rawInviteURI: inviteLink)
            dismiss()
        } catch {
            errorMessage = error.coucouFriendlyMessage
        }
    }
}

private struct ChangeWifiSheet: View {
    let boxName: String
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 20) {
                Text("Changer le Wi-Fi de \(boxName)")
                    .font(.title2.bold())
                    .fontDesign(.rounded)

                LiveLedRingPreview(
                    ringColor: CoucouTheme.bleBlue,
                    centerSymbol: "hand.tap.fill",
                    caption: "Maintenez Rouge + Vert ensemble 5 secondes jusqu’à l’anneau bleu."
                )

                Text("Astuce : le Raspberry Pi 3B utilise le Wi-Fi 2,4 GHz. Si votre box sépare les deux bandes, choisissez le réseau 2,4 GHz.")
                    .font(.footnote)
                    .foregroundStyle(CoucouTheme.inkSecondary)

                Spacer()

                Button("L’anneau est bleu — Continuer") { dismiss() }
                    .buttonStyle(.borderedProminent)
                    .tint(CoucouTheme.bleBlue)
                    .controlSize(.large)
                    .frame(maxWidth: .infinity)
            }
            .padding(24)
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Fermer") { dismiss() }
                }
            }
        }
    }
}
