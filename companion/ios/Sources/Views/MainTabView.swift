import SwiftUI

/// Adaptive HIG shell (`DESIGN.md`):
/// - Box Admins (>= 1 managed box) see a 2-tab iOS TabView (`Messages` + `Mes boîtes`).
/// - Invited Relatives (e.g. Mamie with 0 boxes) see a clean single-stack `Messages` screen.
struct MainTabView: View {
    @Bindable var store: CoucouAppStore
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if store.managedBoxes.isEmpty {
                NavigationStack {
                    MessagesListView(store: store)
                }
            } else {
                TabView {
                    NavigationStack {
                        MessagesListView(store: store)
                    }
                    .tabItem {
                        Label("Messages", systemImage: "bubble.left.and.bubble.right.fill")
                    }

                    NavigationStack {
                        BoxesListView(store: store)
                    }
                    .tabItem {
                        Label("Mes boîtes", systemImage: "radio.fill")
                    }
                }
                .tint(CoucouTheme.talkRedGlyph)
            }
        }
        .task {
            await store.runForegroundAutoSyncLoop()
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active {
                Task { await store.syncAll() }
            }
        }
    }
}

struct MessagesListView: View {
    @Bindable var store: CoucouAppStore
    @State private var showSetupSheet = false
    @State private var showJoinInviteSheet = false
    @State private var showResetConfirm = false

    var body: some View {
        List {
            if store.conversations.isEmpty {
                ContentUnavailableView {
                    Label("Aucun message pour l’instant", systemImage: "waveform.circle")
                        .fontDesign(.rounded)
                } description: {
                    Text("Ajoutez une boîte ou acceptez une invitation familiale pour commencer.")
                }
                .listRowBackground(Color.clear)
            } else {
                ForEach(store.conversations) { contact in
                    NavigationLink {
                        ConversationView(store: store, contactID: contact.id)
                    } label: {
                        HStack(spacing: 14) {
                            CoucouHaloAvatar(
                                name: contact.name,
                                color: contact.color,
                                size: 50,
                                hasUnread: contact.unreadCount > 0
                            )
                            VStack(alignment: .leading, spacing: 4) {
                                HStack {
                                    Text(contact.name)
                                        .font(.headline)
                                        .fontDesign(.rounded)
                                        .foregroundStyle(CoucouTheme.inkPrimary)
                                    Spacer()
                                    if let last = contact.messages.last {
                                        Text(last.createdAt, style: .time)
                                            .font(.caption.monospacedDigit())
                                            .foregroundStyle(CoucouTheme.inkTertiary)
                                    }
                                }
                                HStack(spacing: 6) {
                                    if !contact.isOnline {
                                        Label("Hors ligne", systemImage: "wifi.slash")
                                            .font(.caption)
                                            .foregroundStyle(CoucouTheme.statusOffline)
                                    } else if let last = contact.messages.last {
                                        Text(last.isIncoming ? "Vocal reçu • 0:\(String(format: "%02d", last.durationSeconds))" : "Vocal envoyé • 0:\(String(format: "%02d", last.durationSeconds))")
                                            .font(.subheadline.monospacedDigit())
                                            .foregroundStyle(CoucouTheme.inkSecondary)
                                    } else {
                                        Text("Prêt pour un premier coucou")
                                            .font(.subheadline)
                                            .foregroundStyle(CoucouTheme.inkSecondary)
                                    }
                                    Spacer()
                                    if contact.unreadCount > 0 {
                                        Text("\(contact.unreadCount)")
                                            .font(.caption.bold().monospacedDigit())
                                            .foregroundStyle(.white)
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 3)
                                            .background(CoucouTheme.listenGreenFill, in: Capsule())
                                    }
                                }
                            }
                        }
                        .padding(.vertical, 4)
                    }
                    .listRowBackground(CoucouTheme.surface)
                    .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                        Button(role: .destructive) {
                            store.removeConversation(contactID: contact.id)
                        } label: {
                            Label("Supprimer", systemImage: "trash")
                        }
                    }
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(CoucouTheme.canvas)
        .navigationTitle("Messages")
        .refreshable {
            await store.syncAll()
        }
        .task {
            await store.syncAll()
        }
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button {
                        showJoinInviteSheet = true
                    } label: {
                        Label("Accepter une invitation (QR ou lien)", systemImage: "qrcode.viewfinder")
                    }
                    Button {
                        showSetupSheet = true
                    } label: {
                        Label("Configurer une nouvelle boîte", systemImage: "radio.fill")
                    }
                    Divider()
                    Button(role: .destructive) {
                        showResetConfirm = true
                    } label: {
                        Label("Réinitialiser l’app (tests)", systemImage: "arrow.counterclockwise")
                    }
                } label: {
                    Image(systemName: "plus.circle.fill")
                        .font(.title3)
                        .foregroundStyle(CoucouTheme.talkRedGlyph)
                }
                .accessibilityLabel("Ajouter une boîte ou une invitation")
            }
        }
        .confirmationDialog(
            "Tout effacer sur cet iPhone ?",
            isPresented: $showResetConfirm,
            titleVisibility: .visible
        ) {
            Button("Réinitialiser l’app", role: .destructive) {
                store.resetAllLocalData()
            }
            Button("Annuler", role: .cancel) {}
        } message: {
            Text("Supprime les clés locales, boîtes et vocaux sur ce téléphone pour repartir à zéro.")
        }
        .sheet(isPresented: $showSetupSheet) {
            BoxSetupWizardView(store: store, ownerName: store.userFirstName)
        }
        .sheet(isPresented: $showJoinInviteSheet) {
            JoinInviteSheet(
                store: store,
                relativeName: store.userFirstName.isEmpty ? "Parent" : store.userFirstName
            )
        }
    }
}

struct BoxesListView: View {
    @Bindable var store: CoucouAppStore

    var body: some View {
        List {
            ForEach(store.managedBoxes) { box in
                NavigationLink {
                    BoxDetailView(store: store, boxID: box.id)
                } label: {
                    HStack(spacing: 14) {
                        CoucouHaloAvatar(name: box.name, color: .ciel, size: 48)
                        VStack(alignment: .leading, spacing: 4) {
                            Text(box.name)
                                .font(.headline)
                                .fontDesign(.rounded)
                                .foregroundStyle(CoucouTheme.inkPrimary)
                            HStack(spacing: 10) {
                                Label(
                                    box.isOnline ? "Connectée (\(box.wifiSsid))" : "Hors ligne",
                                    systemImage: box.isOnline ? "checkmark.circle.fill" : "wifi.slash"
                                )
                                .font(.caption)
                                .foregroundStyle(box.isOnline ? CoucouTheme.statusOnline : CoucouTheme.statusOffline)

                                if let fw = box.firmwareVersion {
                                    Text("v\(fw)")
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(CoucouTheme.inkTertiary)
                                }

                                if box.isQuietActive {
                                    Label("Heures calmes", systemImage: "moon.fill")
                                        .font(.caption)
                                        .foregroundStyle(CoucouTheme.statusQuiet)
                                }
                            }
                        }
                    }
                    .padding(.vertical, 4)
                }
                .listRowBackground(CoucouTheme.surface)
                .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                    Button(role: .destructive) {
                        store.removeBox(boxID: box.id)
                    } label: {
                        Label("Supprimer", systemImage: "trash")
                    }
                }
            }

            Section {} footer: {
                Text("Coucou App \(store.appVersionLabel) • 100 % privé, sans serveur cloud")
                    .font(.caption)
                    .foregroundStyle(CoucouTheme.inkTertiary)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .padding(.top, 8)
            }
        }
        .scrollContentBackground(.hidden)
        .background(CoucouTheme.canvas)
        .navigationTitle("Mes boîtes")
        .refreshable {
            await store.refreshAllManagedBoxes()
        }
        .task {
            await store.refreshAllManagedBoxes()
        }
    }
}
