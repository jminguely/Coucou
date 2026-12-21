import SwiftUI

/// Managed Coucou Box administration screen: volume cap, quiet hours, contacts &
/// 3-step NFC photo card wizard, invite QR/link sheet, and guided Wi-Fi reconfiguration.
struct BoxDetailView: View {
    @Bindable var store: CoucouAppStore
    @Binding var box: ManagedCoucouBox

    @State private var selectedContactForNfc: FamilyContactItem?
    @State private var showInviteSheet = false
    @State private var showWifiSheet = false

    var body: some View {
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
                            CoucouHaloAvatar(name: contact.name, color: contact.color, size: 42)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(contact.name)
                                    .font(.headline)
                                    .fontDesign(.rounded)
                                    .foregroundStyle(CoucouTheme.inkPrimary)
                                Text(contact.hasNfcCard ? "Carte photo prête • \(contact.color.frenchName)" : "Pas encore de carte photo")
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
            }

            Section("Volume et heures calmes") {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Volume maximum")
                            .foregroundStyle(CoucouTheme.inkPrimary)
                        Spacer()
                        Text("\(Int(box.maxVolumePct)) %")
                            .font(.subheadline.weight(.semibold).monospacedDigit())
                            .foregroundStyle(CoucouTheme.inkSecondary)
                    }
                    Slider(value: $box.maxVolumePct, in: 20...100, step: 5) { editing in
                        if !editing {
                            #if DEBUG && targetEnvironment(simulator)
                            if let port = box.simPort {
                                Task {
                                    await SimBoxBridgeClient.updateSettings(
                                        port: port,
                                        maxVolumePct: Int(box.maxVolumePct),
                                        quietStartMin: box.quietStartHour * 60 + box.quietStartMinute,
                                        quietEndMin: box.quietEndHour * 60 + box.quietEndMinute
                                    )
                                }
                            }
                            #endif
                        }
                    }
                    .tint(CoucouTheme.listenGreenFill)
                }
                .listRowBackground(CoucouTheme.surface)

                HStack {
                    Label("Heures calmes", systemImage: "moon.fill")
                        .foregroundStyle(CoucouTheme.statusQuiet)
                    Spacer()
                    Text("\(String(format: "%02d:%02d", box.quietStartHour, box.quietStartMinute)) – \(String(format: "%02d:%02d", box.quietEndHour, box.quietEndMinute))")
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(CoucouTheme.inkSecondary)
                }
                .listRowBackground(CoucouTheme.surface)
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
        }
        .scrollContentBackground(.hidden)
        .background(CoucouTheme.canvas)
        .navigationTitle(box.name)
        .navigationBarTitleDisplayMode(.inline)
        .sheet(item: $selectedContactForNfc) { contact in
            NfcCardPairingSheet(
                boxName: box.name,
                simPort: box.simPort,
                contact: contact
            ) { chosenColor, cardUid in
                store.pairNfcCard(boxID: box.id, contactID: contact.id, color: chosenColor, cardUid: cardUid)
                Task { await store.syncSimulatedBoxes() }
            }
        }
        .refreshable {
            await store.syncSimulatedBoxes()
        }
        .task {
            await store.syncSimulatedBoxes()
        }
        .sheet(isPresented: $showInviteSheet) {
            InviteRelativeSheet(boxName: box.name)
        }
        .sheet(isPresented: $showWifiSheet) {
            ChangeWifiSheet(boxName: box.name)
        }
    }
}

/// 3-step NFC photo card wizard (`PRODUCT.md` Journey 4):
/// 1) Record spoken name -> 2) Pick 1 of 8 calibrated LED colors -> 3) Place blank card on box.
private struct NfcCardPairingSheet: View {
    let boxName: String
    let simPort: Int?
    let contact: FamilyContactItem
    let onPaired: (CoucouContactColor, String?) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var step = 1
    @State private var isRecordingLabel = false
    @State private var recordedLabelPcm: [Int16] = []
    @State private var selectedColor: CoucouContactColor
    @State private var waitingForBoxCard = false

    init(
        boxName: String,
        simPort: Int?,
        contact: FamilyContactItem,
        onPaired: @escaping (CoucouContactColor, String?) -> Void
    ) {
        self.boxName = boxName
        self.simPort = simPort
        self.contact = contact
        self.onPaired = onPaired
        self._selectedColor = State(initialValue: contact.color)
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
                    Text("Choisir la couleur de l’anneau LED")
                        .font(.title2.bold())
                        .fontDesign(.rounded)

                    LiveLedRingPreview(
                        ringColor: selectedColor.uiColor,
                        centerSymbol: "sparkles",
                        caption: "Aperçu en direct sur \(boxName) : \(selectedColor.frenchName)"
                    )

                    LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 12), count: 4), spacing: 12) {
                        ForEach(CoucouContactColor.allCases) { color in
                            Button {
                                selectedColor = color
                                #if DEBUG && targetEnvironment(simulator)
                                if let port = simPort {
                                    Task { await SimBoxBridgeClient.previewLed(port: port, colorId: color.rawValue) }
                                }
                                #endif
                            } label: {
                                VStack(spacing: 6) {
                                    Circle()
                                        .fill(color.uiColor)
                                        .frame(width: 40, height: 40)
                                        .overlay(
                                            Circle()
                                                .stroke(CoucouTheme.inkPrimary, lineWidth: selectedColor == color ? 3 : 0)
                                                .padding(-3)
                                        )
                                    Text(color.frenchName)
                                        .font(.caption2)
                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                }
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    Spacer()

                    Button("Passer à la carte NFC") {
                        step = 3
                        Task { await startLiveBoxPairingAndPoll() }
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(CoucouTheme.talkRedFill)
                    .controlSize(.large)
                    .frame(maxWidth: .infinity)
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
                        centerSymbol: "wave.3.up",
                        caption: waitingForBoxCard ? "Boîte prête — en attente de la carte vierge…" : "En attente d’une carte sur la boîte (30 s)…"
                    )

                    Spacer()

                    if simPort == nil {
                        Button("Confirmer la détection") {
                            onPaired(selectedColor, nil)
                            dismiss()
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(CoucouTheme.listenGreenFill)
                        .controlSize(.large)
                        .frame(maxWidth: .infinity)
                    }
                }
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

    private func startLiveBoxPairingAndPoll() async {
        #if DEBUG && targetEnvironment(simulator)
        guard let port = simPort, let peerHex = contact.peerNodeIdHex else { return }
        waitingForBoxCard = true
        try? await SimBoxBridgeClient.startNfcPairing(
            port: port,
            peerNodeIdHex: peerHex,
            colorId: selectedColor.rawValue
        )
        // Poll until the user clicks "Poser une carte vierge" in CoucouSimulator.app (up to 35 s)
        for _ in 0..<45 {
            try? await Task.sleep(for: .milliseconds(750))
            if let status = try? await SimBoxBridgeClient.fetchStatus(port: port),
               let peer = status.peers.first(where: { $0.node_id_hex == peerHex }),
               let uid = peer.card_uid {
                onPaired(selectedColor, uid)
                dismiss()
                return
            }
        }
        waitingForBoxCard = false
        #endif
    }
}

private struct InviteRelativeSheet: View {
    let boxName: String
    @Environment(\.dismiss) private var dismiss
    @State private var isCoParent = false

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

                Text(
                    isCoParent
                    ? "Un autre parent peut aussi gérer le Wi-Fi, le volume, les heures calmes et les cartes NFC."
                    : "Idéal pour Mamie, Tonton ou la boîte d’un cousin : uniquement pour échanger des vocaux."
                )
                .font(.subheadline)
                .foregroundStyle(CoucouTheme.inkSecondary)

                VStack(spacing: 12) {
                    Image(systemName: "qrcode")
                        .resizable()
                        .scaledToFit()
                        .frame(width: 140, height: 140)
                        .foregroundStyle(CoucouTheme.inkPrimary)
                    Text("Invitation à usage unique valable 24 h")
                        .font(.caption)
                        .foregroundStyle(CoucouTheme.inkTertiary)
                }
                .frame(maxWidth: .infinity)
                .padding(24)
                .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(CoucouTheme.hairline))

                ShareLink(item: "coucou://invite/v1?p=demo-invite") {
                    Label("Partager le lien d’invitation", systemImage: "square.and.arrow.up")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .tint(CoucouTheme.talkRedFill)
                .controlSize(.large)

                Spacer()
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
