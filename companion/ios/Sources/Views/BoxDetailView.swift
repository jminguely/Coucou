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

    private var waitForReplyBinding: Binding<Bool> {
        Binding(
            get: { box?.waitForReplyBeforeNext ?? false },
            set: { newVal in
                guard let idx = store.managedBoxes.firstIndex(where: { $0.id == boxID }) else { return }
                store.managedBoxes[idx].waitForReplyBeforeNext = newVal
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
                    quietEndMin: box.quietEndHour * 60 + box.quietEndMinute,
                    waitForReplyBeforeNext: box.waitForReplyBeforeNext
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
                                        let nfcSummary = contact.hasNfcCard ? "Carte NFC prête" : "Aucune carte NFC"
                                        let voiceWarning = contact.hasSpokenName ? "" : " • Prénom vocal à enregistrer"
                                        Text("\(contact.isBox ? "Boîte • " : "")\(nfcSummary) • \(contact.colorDisplayLabel)\(voiceWarning)")
                                            .font(.footnote)
                                            .foregroundStyle(contact.hasNfcCard && contact.hasSpokenName ? CoucouTheme.inkSecondary : CoucouTheme.statusOffline)
                                    }
                                    Spacer()
                                    Image(systemName: "chevron.right")
                                        .font(.footnote.weight(.semibold))
                                        .foregroundStyle(CoucouTheme.inkTertiary)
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

                    Section {
                        Toggle(isOn: waitForReplyBinding) {
                            Label("1 message avant réponse", systemImage: "hourglass")
                                .foregroundStyle(CoucouTheme.inkPrimary)
                        }
                        .tint(CoucouTheme.listenGreenFill)
                        .listRowBackground(CoucouTheme.surface)
                    } header: {
                        Text("Rythme des échanges")
                    } footer: {
                        Text("Quand cette option est activée, l’enfant peut envoyer 1 seul message par contact tant que celui-ci n’a pas répondu.")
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
                    ContactEditorSheet(
                        store: store,
                        boxID: boxID,
                        boxName: box.name,
                        simPort: box.simPort,
                        contact: contact
                    ) {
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
                    BoxSetupWizardView(
                        store: store,
                        ownerName: store.userFirstName.isEmpty ? "Parent" : store.userFirstName
                    )
                    .onDisappear {
                        Task { await store.refreshRealBoxState(boxID: boxID) }
                    }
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

/// Unified Contact Sheet: independently edit a person's display name, spoken voice label
/// (re-record or listen to existing box audio), uni/duotone LED colors (live preview),
/// physical NFC photo card (pair, replace, or unlink without re-recording), or revoke access.
private struct ContactEditorSheet: View {
    @Bindable var store: CoucouAppStore
    let boxID: UUID
    let boxName: String
    let simPort: Int?
    let contact: FamilyContactItem
    let onChanged: () -> Void

    @Environment(\.dismiss) private var dismiss

    // Editable drafts
    @State private var draftName: String
    @State private var selectedColor: CoucouContactColor
    @State private var selectedSecondaryColor: CoucouContactColor?
    @State private var recordedLabelPcm: [Int16] = []

    // Baseline values (updated after every save so `hasUnsavedChanges` stays accurate)
    @State private var savedName: String
    @State private var savedColor: CoucouContactColor
    @State private var savedSecondaryColor: CoucouContactColor?
    @State private var hasSpokenNameOnBox: Bool
    @State private var currentCardUid: String?

    // Audio recording / playback state
    @State private var isRecordingLabel = false
    @State private var pressStartedAt: Date?
    @State private var cachedBoxSpokenPcm: [Int16]?
    @State private var isFetchingSpokenAudio = false

    // Async action & modal state
    @State private var isSaving = false
    @State private var isUnlinkingCard = false
    @State private var isRevoking = false
    @State private var showNfcTapSheet = false
    @State private var showUnlinkConfirm = false
    @State private var showRevokeConfirm = false
    @State private var statusBanner: String?
    @State private var errorMessage: String?

    init(
        store: CoucouAppStore,
        boxID: UUID,
        boxName: String,
        simPort: Int?,
        contact: FamilyContactItem,
        onChanged: @escaping () -> Void
    ) {
        self.store = store
        self.boxID = boxID
        self.boxName = boxName
        self.simPort = simPort
        self.contact = contact
        self.onChanged = onChanged
        self._draftName = State(initialValue: contact.name)
        self._selectedColor = State(initialValue: contact.color)
        self._selectedSecondaryColor = State(initialValue: contact.secondaryColor)
        self._savedName = State(initialValue: contact.name)
        self._savedColor = State(initialValue: contact.color)
        self._savedSecondaryColor = State(initialValue: contact.secondaryColor)
        self._hasSpokenNameOnBox = State(initialValue: contact.hasSpokenName)
        self._currentCardUid = State(initialValue: contact.cardUid)
    }

    private var trimmedDraftName: String {
        draftName.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var normalizedSecondary: CoucouContactColor? {
        selectedSecondaryColor == selectedColor ? nil : selectedSecondaryColor
    }

    private var hasUnsavedChanges: Bool {
        trimmedDraftName != savedName
            || selectedColor != savedColor
            || normalizedSecondary != savedSecondaryColor
            || !recordedLabelPcm.isEmpty
    }

    private var isCurrentUser: Bool {
        guard let peerHex = contact.peerNodeIdHex, let myHex = store.localNodeIdHex else {
            return false
        }
        return peerHex == myHex
    }

    private var roleBadgeLabel: String {
        if contact.isBox { return "Boîte Coucou" }
        return contact.isAdmin ? "Parent admin" : "Contact"
    }

    private var colorPreviewCaption: String {
        if let sec = normalizedSecondary {
            return "Duotone en direct sur \(boxName) : \(selectedColor.frenchName) & \(sec.frenchName)"
        }
        return "Couleur unie en direct sur \(boxName) : \(selectedColor.frenchName)"
    }

    var body: some View {
        NavigationStack {
            List {
                if let errorMessage {
                    Section {
                        Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.talkRedGlyph)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .listRowBackground(CoucouTheme.talkRedFill.opacity(0.08))
                } else if let statusBanner {
                    Section {
                        Label(statusBanner, systemImage: "checkmark.circle.fill")
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(CoucouTheme.statusOnline)
                    }
                    .listRowBackground(CoucouTheme.statusOnline.opacity(0.08))
                }

                // 1. Identity & editable display name
                Section("Identité") {
                    HStack(spacing: 14) {
                        CoucouHaloAvatar(
                            name: trimmedDraftName.isEmpty ? contact.name : trimmedDraftName,
                            color: selectedColor,
                            secondaryColor: normalizedSecondary,
                            size: 52
                        )
                        VStack(alignment: .leading, spacing: 6) {
                            TextField("Prénom affiché", text: $draftName)
                                .font(.headline)
                                .fontDesign(.rounded)
                                .foregroundStyle(CoucouTheme.inkPrimary)
                                .textInputAutocapitalization(.words)
                                .disableAutocorrection(true)

                            Text(roleBadgeLabel)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(CoucouTheme.inkSecondary)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(CoucouTheme.surfaceSubtle, in: Capsule())
                        }
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(CoucouTheme.surface)
                }

                // 2. Spoken Voice Label (record, replay draft or fetch & play existing box audio)
                Section {
                    HStack {
                        Label("Prénom vocal", systemImage: "waveform")
                            .foregroundStyle(CoucouTheme.inkPrimary)
                        Spacer()
                        if !recordedLabelPcm.isEmpty {
                            Text("Nouveau • à enregistrer")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(CoucouTheme.statusOffline)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(CoucouTheme.statusOffline.opacity(0.14), in: Capsule())
                        } else if hasSpokenNameOnBox {
                            Label("Enregistré", systemImage: "checkmark.circle.fill")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(CoucouTheme.statusOnline)
                        } else {
                            Text("À configurer")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(CoucouTheme.statusOffline)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(CoucouTheme.statusOffline.opacity(0.14), in: Capsule())
                        }
                    }
                    .listRowBackground(CoucouTheme.surface)

                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 12) {
                            // Supports BOTH quick tap-to-start/stop AND press-and-hold!
                            HStack(spacing: 8) {
                                Image(systemName: isRecordingLabel ? "stop.fill" : "mic.fill")
                                Text(
                                    isRecordingLabel
                                        ? "Relâcher ou toucher pour arrêter"
                                        : (recordedLabelPcm.isEmpty && !hasSpokenNameOnBox
                                           ? "Dire « \(trimmedDraftName.isEmpty ? contact.name : trimmedDraftName) »"
                                           : "Réenregistrer la voix")
                                )
                                .lineLimit(1)
                                .minimumScaleFactor(0.85)
                            }
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.white)
                            .frame(maxWidth: .infinity, minHeight: 48)
                            .padding(.horizontal, 12)
                            .background(
                                isRecordingLabel ? CoucouTheme.talkRedGlyph : CoucouTheme.talkRedFill,
                                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                            )
                            .contentShape(Rectangle())
                            .gesture(
                                DragGesture(minimumDistance: 0)
                                    .onChanged { _ in
                                        guard pressStartedAt == nil else { return }
                                        pressStartedAt = Date()
                                        if !isRecordingLabel {
                                            startSpokenRecording()
                                        }
                                    }
                                    .onEnded { _ in
                                        let held = pressStartedAt.map { Date().timeIntervalSince($0) } ?? 0
                                        pressStartedAt = nil
                                        if isRecordingLabel && held >= 0.35 {
                                            stopSpokenRecording()
                                        } else if isRecordingLabel && held < 0.35 {
                                            // If we were ALREADY recording before this quick tap, stop;
                                            // if this quick tap just started recording, keep recording until next tap!
                                            if shouldStopOnNextTap {
                                                stopSpokenRecording()
                                            } else {
                                                shouldStopOnNextTap = true
                                            }
                                        }
                                    }
                            )

                            if (!recordedLabelPcm.isEmpty || hasSpokenNameOnBox) && !isRecordingLabel {
                                Button {
                                    Task { await playCurrentSpokenName() }
                                } label: {
                                    Group {
                                        if isFetchingSpokenAudio {
                                            ProgressView()
                                                .tint(.white)
                                        } else {
                                            Image(systemName: "play.fill")
                                                .font(.headline)
                                                .foregroundStyle(.white)
                                        }
                                    }
                                    .frame(width: 48, height: 48)
                                    .background(CoucouTheme.listenGreenFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                }
                                .buttonStyle(.plain)
                                .disabled(isFetchingSpokenAudio)
                                .accessibilityLabel("Écouter le prénom vocal")
                            }
                        }

                        if !recordedLabelPcm.isEmpty {
                            HStack {
                                let secs = max(1, Int((Double(recordedLabelPcm.count) / 24_000.0).rounded()))
                                Text("Nouvelle prise prête (~\(secs) s) — appuyez sur Enregistrer.")
                                    .font(.caption)
                                    .foregroundStyle(CoucouTheme.inkSecondary)
                                Spacer()
                                Button("Annuler la prise") {
                                    recordedLabelPcm = []
                                }
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                                .buttonStyle(.plain)
                            }
                        } else if hasSpokenNameOnBox {
                            Text("Si vous ne réenregistrez pas, la voix actuelle sur la boîte est conservée.")
                                .font(.caption)
                                .foregroundStyle(CoucouTheme.inkTertiary)
                        } else {
                            Text("Maintenez le bouton (ou touchez pour démarrer/arrêter) afin que la boîte annonce ce prénom.")
                                .font(.caption)
                                .foregroundStyle(CoucouTheme.inkTertiary)
                        }
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(CoucouTheme.surface)
                } header: {
                    Text("Prénom vocal")
                }

                // 3. LED Colors (Uni or Duotone, live preview on box)
                Section("Couleur(s) LED de la carte") {
                    VStack(alignment: .leading, spacing: 16) {
                        LiveLedRingPreview(
                            ringColor: selectedColor.uiColor,
                            secondaryRingColor: normalizedSecondary?.uiColor,
                            primaryNeedsStroke: selectedColor == .neige,
                            secondaryNeedsStroke: normalizedSecondary == .neige,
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
                                if normalizedSecondary != nil {
                                    Button("Uni") {
                                        selectedSecondaryColor = nil
                                        triggerLiveLedPreview()
                                    }
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(CoucouTheme.talkRedGlyph)
                                    .buttonStyle(.plain)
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
                                            .frame(width: 36, height: 36)
                                            .overlay(
                                                Image(systemName: "circle.slash")
                                                    .font(.subheadline.weight(.semibold))
                                                    .foregroundStyle(CoucouTheme.inkSecondary)
                                            )
                                            .overlay(
                                                Circle()
                                                    .stroke(CoucouTheme.inkPrimary, lineWidth: normalizedSecondary == nil ? 2.5 : 0)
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
                                        isSelected: normalizedSecondary == color
                                    ) {
                                        selectedSecondaryColor = color
                                        triggerLiveLedPreview()
                                    }
                                }
                            }
                        }
                    }
                    .padding(.vertical, 6)
                    .listRowBackground(CoucouTheme.surface)
                }

                // 4. Physical NFC Photo Card (independent pair / replace / unlink)
                Section {
                    HStack {
                        Label(
                            currentCardUid != nil ? "Carte NFC associée" : "Aucune carte NFC",
                            systemImage: currentCardUid != nil ? "wave.3.up.circle.fill" : "wave.3.up.circle"
                        )
                        .foregroundStyle(currentCardUid != nil ? CoucouTheme.statusOnline : CoucouTheme.inkPrimary)
                        Spacer()
                        if let uid = currentCardUid {
                            Text("•••\(uid.suffix(6))")
                                .font(.caption.monospaced())
                                .foregroundStyle(CoucouTheme.inkSecondary)
                        } else {
                            Text("À configurer")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(CoucouTheme.statusOffline)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(CoucouTheme.statusOffline.opacity(0.14), in: Capsule())
                        }
                    }
                    .listRowBackground(CoucouTheme.surface)

                    Button {
                        Task { await prepareAndOpenNfcTapSheet() }
                    } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "wave.3.right.circle.fill")
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                            Text(currentCardUid == nil ? "Associer une carte NFC" : "Remplacer la carte NFC")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                        }
                    }
                    .disabled(isSaving || isRecordingLabel)
                    .listRowBackground(CoucouTheme.surface)

                    if currentCardUid != nil && simPort == nil {
                        Button(role: .destructive) {
                            showUnlinkConfirm = true
                        } label: {
                            HStack(spacing: 10) {
                                if isUnlinkingCard {
                                    ProgressView()
                                        .controlSize(.small)
                                } else {
                                    Image(systemName: "link.badge.minus")
                                }
                                Text("Dissocier la carte NFC")
                            }
                        }
                        .disabled(isUnlinkingCard || isSaving)
                        .listRowBackground(CoucouTheme.surface)
                    }
                } header: {
                    Text("Carte photo NFC")
                } footer: {
                    Text("Vous pouvez associer, remplacer ou dissocier la carte NFC indépendamment du prénom vocal et des couleurs.")
                }

                // 5. Danger zone: Remove / revoke contact from the box (guarded against self-lockout)
                if simPort == nil {
                    Section {
                        if isCurrentUser {
                            HStack(spacing: 10) {
                                Image(systemName: "person.badge.shield.checkmark.fill")
                                    .foregroundStyle(CoucouTheme.inkTertiary)
                                Text("C’est votre compte administrateur — vous ne pouvez pas vous retirer vous-même.")
                                    .font(.footnote)
                                    .foregroundStyle(CoucouTheme.inkTertiary)
                            }
                            .listRowBackground(CoucouTheme.surface)
                        } else {
                            Button(role: .destructive) {
                                showRevokeConfirm = true
                            } label: {
                                HStack(spacing: 10) {
                                    if isRevoking {
                                        ProgressView()
                                            .controlSize(.small)
                                    } else {
                                        Image(systemName: "person.crop.circle.badge.xmark")
                                    }
                                    Text("Retirer « \(trimmedDraftName.isEmpty ? contact.name : trimmedDraftName) » de la boîte")
                                }
                            }
                            .disabled(isRevoking || isSaving)
                            .listRowBackground(CoucouTheme.surface)
                        }
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(CoucouTheme.canvas)
            .navigationTitle(trimmedDraftName.isEmpty ? contact.name : trimmedDraftName)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Fermer") {
                        if isRecordingLabel {
                            _ = IOSVoiceAudioEngine.shared.stopRecording()
                            isRecordingLabel = false
                        }
                        dismiss()
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if isSaving {
                        ProgressView()
                            .controlSize(.small)
                    } else {
                        Button("Enregistrer") {
                            Task { await saveProfileEdits(dismissOnSuccess: true) }
                        }
                        .fontWeight(.semibold)
                        .disabled(!hasUnsavedChanges || isRecordingLabel || trimmedDraftName.isEmpty)
                    }
                }
            }
            .confirmationDialog(
                "Dissocier la carte NFC de « \(trimmedDraftName.isEmpty ? contact.name : trimmedDraftName) » ?",
                isPresented: $showUnlinkConfirm,
                titleVisibility: .visible
            ) {
                Button("Dissocier la carte", role: .destructive) {
                    Task { await unlinkNfcCard() }
                }
                Button("Annuler", role: .cancel) {}
            } message: {
                Text("La carte physique pourra être réutilisée pour quelqu’un d’autre. Le contact, sa voix et ses messages restent intacts sur \(boxName).")
            }
            .confirmationDialog(
                "Retirer « \(trimmedDraftName.isEmpty ? contact.name : trimmedDraftName) » de \(boxName) ?",
                isPresented: $showRevokeConfirm,
                titleVisibility: .visible
            ) {
                Button("Retirer de la boîte", role: .destructive) {
                    Task { await revokeContact() }
                }
                Button("Annuler", role: .cancel) {}
            } message: {
                Text("Ce contact n’aura plus accès à \(boxName) et sa carte NFC sera immédiatement désactivée.")
            }
            .sheet(isPresented: $showNfcTapSheet) {
                NfcTapSubSheet(
                    store: store,
                    boxID: boxID,
                    boxName: boxName,
                    simPort: simPort,
                    contactName: trimmedDraftName.isEmpty ? contact.name : trimmedDraftName,
                    peerNodeIdHex: contact.peerNodeIdHex,
                    primaryColor: selectedColor,
                    secondaryColor: normalizedSecondary,
                    previousCardUid: currentCardUid
                ) { newUid in
                    currentCardUid = newUid
                    statusBanner = "Carte NFC associée ✓"
                    errorMessage = nil
                    onChanged()
                }
                .presentationDetents([.medium])
                .presentationDragIndicator(.visible)
            }
            .onDisappear {
                if isRecordingLabel {
                    _ = IOSVoiceAudioEngine.shared.stopRecording()
                    isRecordingLabel = false
                }
            }
        }
    }

    @State private var shouldStopOnNextTap = false
    @State private var spokenRecordLimitTask: Task<Void, Never>?

    private func startSpokenRecording() {
        errorMessage = nil
        statusBanner = nil
        shouldStopOnNextTap = false
        isRecordingLabel = true
        spokenRecordLimitTask?.cancel()
        Task {
            let started = await IOSVoiceAudioEngine.shared.startRecording()
            if !started {
                isRecordingLabel = false
                errorMessage = "Accès au micro refusé. Activez le micro dans Réglages > Coucou."
                return
            }
            if !isRecordingLabel {
                // User already released or dismissed while mic permission dialog was up.
                _ = IOSVoiceAudioEngine.shared.stopRecording()
                return
            }
            spokenRecordLimitTask = Task {
                try? await Task.sleep(for: .seconds(10))
                if !Task.isCancelled && isRecordingLabel {
                    stopSpokenRecording()
                }
            }
        }
    }

    private func stopSpokenRecording() {
        spokenRecordLimitTask?.cancel()
        spokenRecordLimitTask = nil
        isRecordingLabel = false
        shouldStopOnNextTap = false
        let pcm = IOSVoiceAudioEngine.shared.stopRecording()
        if !pcm.isEmpty {
            recordedLabelPcm = pcm
        }
    }

    private func playCurrentSpokenName() async {
        errorMessage = nil
        if !recordedLabelPcm.isEmpty {
            IOSVoiceAudioEngine.shared.play(pcm: recordedLabelPcm)
            return
        }
        if let cached = cachedBoxSpokenPcm, !cached.isEmpty {
            IOSVoiceAudioEngine.shared.play(pcm: cached)
            return
        }
        guard simPort == nil, let peerHex = contact.peerNodeIdHex else { return }
        isFetchingSpokenAudio = true
        defer { isFetchingSpokenAudio = false }
        do {
            let pcm = try await store.fetchRealSpokenLabelPcm(boxID: boxID, peerNodeIdHex: peerHex)
            if pcm.isEmpty {
                errorMessage = "Aucun enregistrement vocal trouvé sur la boîte."
            } else {
                cachedBoxSpokenPcm = pcm
                IOSVoiceAudioEngine.shared.play(pcm: pcm)
            }
        } catch {
            errorMessage = error.coucouFriendlyMessage
        }
    }

    @discardableResult
    private func saveProfileEdits(dismissOnSuccess: Bool) async -> Bool {
        errorMessage = nil
        statusBanner = nil
        let finalName = trimmedDraftName
        guard !finalName.isEmpty else { return false }

        if simPort != nil {
            store.pairNfcCard(
                boxID: boxID,
                contactID: contact.id,
                color: selectedColor,
                secondaryColor: normalizedSecondary,
                cardUid: currentCardUid
            )
            savedName = finalName
            savedColor = selectedColor
            savedSecondaryColor = normalizedSecondary
            if !recordedLabelPcm.isEmpty {
                cachedBoxSpokenPcm = recordedLabelPcm
                recordedLabelPcm = []
                hasSpokenNameOnBox = true
            }
            onChanged()
            if dismissOnSuccess { dismiss() }
            return true
        }

        guard let peerHex = contact.peerNodeIdHex else { return false }
        isSaving = true
        defer { isSaving = false }
        do {
            try await store.updateRealContact(
                boxID: boxID,
                peerNodeIdHex: peerHex,
                displayName: finalName,
                color: selectedColor,
                secondaryColor: normalizedSecondary,
                spokenPcm: recordedLabelPcm
            )
            savedName = finalName
            savedColor = selectedColor
            savedSecondaryColor = normalizedSecondary
            if !recordedLabelPcm.isEmpty {
                cachedBoxSpokenPcm = recordedLabelPcm
                recordedLabelPcm = []
                hasSpokenNameOnBox = true
            }
            statusBanner = "Modifications enregistrées sur \(boxName) ✓"
            onChanged()
            if dismissOnSuccess {
                dismiss()
            }
            return true
        } catch {
            errorMessage = error.coucouFriendlyMessage
            return false
        }
    }

    private func prepareAndOpenNfcTapSheet() async {
        errorMessage = nil
        if hasUnsavedChanges {
            let ok = await saveProfileEdits(dismissOnSuccess: false)
            guard ok else { return }
        }
        showNfcTapSheet = true
    }

    private func unlinkNfcCard() async {
        guard let peerHex = contact.peerNodeIdHex else { return }
        errorMessage = nil
        statusBanner = nil
        isUnlinkingCard = true
        defer { isUnlinkingCard = false }
        do {
            try await store.removeRealNfcCard(boxID: boxID, peerNodeIdHex: peerHex)
            currentCardUid = nil
            statusBanner = "Carte NFC dissociée ✓"
            onChanged()
        } catch {
            errorMessage = error.coucouFriendlyMessage
        }
    }

    private func revokeContact() async {
        guard let peerHex = contact.peerNodeIdHex else { return }
        errorMessage = nil
        isRevoking = true
        defer { isRevoking = false }
        do {
            try await store.revokeRealPeer(boxID: boxID, peerNodeIdHex: peerHex)
            onChanged()
            dismiss()
        } catch {
            errorMessage = error.coucouFriendlyMessage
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
                    .frame(width: 36, height: 36)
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
                    secondaryColor: normalizedSecondary
                )
            }
        }
    }
}

/// Focused `.medium` sub-sheet presented while waiting for the parent to tap an NFC card on the box.
private struct NfcTapSubSheet: View {
    @Bindable var store: CoucouAppStore
    let boxID: UUID
    let boxName: String
    let simPort: Int?
    let contactName: String
    let peerNodeIdHex: String?
    let primaryColor: CoucouContactColor
    let secondaryColor: CoucouContactColor?
    let previousCardUid: String?
    let onPaired: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var waitingForBoxCard = false
    @State private var pairingError: String?

    var body: some View {
        NavigationStack {
            VStack(spacing: 18) {
                Text(
                    simPort != nil
                        ? "Dans CoucouSimulator.app (sur votre Mac), cliquez sur « Poser une carte vierge »."
                        : "Posez la carte NFC sur l’anneau de \(boxName). Dès qu’elle émet un carillon, c’est associé."
                )
                .font(.subheadline)
                .foregroundStyle(CoucouTheme.inkSecondary)
                .multilineTextAlignment(.center)

                LiveLedRingPreview(
                    ringColor: primaryColor.uiColor,
                    secondaryRingColor: secondaryColor?.uiColor,
                    primaryNeedsStroke: primaryColor == .neige,
                    secondaryNeedsStroke: secondaryColor == .neige,
                    centerSymbol: "wave.3.up",
                    caption: waitingForBoxCard
                        ? "Boîte prête — posez la carte sur l’anneau lumineux…"
                        : "Activation du lecteur NFC sur \(boxName)…"
                )

                if let pairingError {
                    Text(pairingError)
                        .font(.footnote)
                        .foregroundStyle(CoucouTheme.talkRedGlyph)
                        .multilineTextAlignment(.center)
                }

                Spacer(minLength: 0)
            }
            .padding(20)
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .navigationTitle("Carte NFC • \(contactName)")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Annuler") {
                        if simPort == nil {
                            Task { await store.cancelRealNfcPairing(boxID: boxID) }
                        }
                        dismiss()
                    }
                }
            }
            .task {
                await startAndPollNfcPairing()
            }
        }
    }

    private func startAndPollNfcPairing() async {
        pairingError = nil
        guard let peerHex = peerNodeIdHex else { return }

        #if DEBUG && targetEnvironment(simulator)
        if let port = simPort {
            waitingForBoxCard = true
            try? await SimBoxBridgeClient.startNfcPairing(
                port: port,
                peerNodeIdHex: peerHex,
                colorId: primaryColor.rawValue
            )
            for _ in 0..<45 {
                if Task.isCancelled { return }
                try? await Task.sleep(for: .milliseconds(750))
                if let status = try? await SimBoxBridgeClient.fetchStatus(port: port),
                   let peer = status.peers.first(where: { $0.node_id_hex == peerHex }),
                   let uid = peer.card_uid {
                    onPaired(uid)
                    dismiss()
                    return
                }
            }
            waitingForBoxCard = false
            return
        }
        #endif

        do {
            try await store.startRealNfcPairingOnly(boxID: boxID, peerNodeIdHex: peerHex)
            waitingForBoxCard = true
            for _ in 0..<35 {
                if Task.isCancelled { return }
                try? await Task.sleep(for: .milliseconds(900))
                await store.refreshRealBoxState(boxID: boxID)
                if let updatedBox = store.managedBoxes.first(where: { $0.id == boxID }),
                   let updatedPeer = updatedBox.contacts.first(where: { $0.peerNodeIdHex == peerHex }),
                   let newUid = updatedPeer.cardUid,
                   (previousCardUid == nil || newUid != previousCardUid) {
                    #if canImport(UIKit)
                    UINotificationFeedbackGenerator().notificationOccurred(.success)
                    #endif
                    onPaired(newUid)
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
