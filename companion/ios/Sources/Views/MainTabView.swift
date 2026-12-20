import SwiftUI

/// Adaptive HIG shell (`DESIGN.md`):
/// - Box Admins (>= 1 managed box) see a 2-tab iOS TabView (`Messages` + `Mes boîtes`).
/// - Invited Relatives (e.g. Mamie with 0 boxes) see a clean single-stack `Messages` screen.
struct MainTabView: View {
    @Bindable var store: CoucouAppStore

    var body: some View {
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
}

struct MessagesListView: View {
    @Bindable var store: CoucouAppStore
    @State private var showSetupSheet = false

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
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(CoucouTheme.canvas)
        .navigationTitle("Messages")
        .refreshable {
            await store.syncSimulatedBoxes()
        }
        .task {
            await store.syncSimulatedBoxes()
        }
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    showSetupSheet = true
                } label: {
                    Image(systemName: "plus.circle.fill")
                        .font(.title3)
                        .foregroundStyle(CoucouTheme.talkRedGlyph)
                }
                .accessibilityLabel("Ajouter une boîte ou une invitation")
            }
        }
        .sheet(isPresented: $showSetupSheet) {
            BoxSetupWizardView(store: store, ownerName: store.userFirstName)
        }
    }
}

struct BoxesListView: View {
    @Bindable var store: CoucouAppStore

    var body: some View {
        List {
            ForEach($store.managedBoxes) { $box in
                NavigationLink {
                    BoxDetailView(store: store, box: $box)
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
            }
        }
        .scrollContentBackground(.hidden)
        .background(CoucouTheme.canvas)
        .navigationTitle("Mes boîtes")
    }
}
