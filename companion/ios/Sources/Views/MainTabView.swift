import SwiftUI

/// Unified single-page Coucou home screen:
/// - Global top bar with vector cuckoo-clock branding ("Coucou") and `+` add menu.
/// - Generous, airy conversation cards for every paired box / family contact.
/// - Box administration lives directly inside each box conversation via the top-right gear button (for Admins).
struct MainTabView: View {
    @Bindable var store: CoucouAppStore
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        NavigationStack {
            CoucouHomeView(store: store)
        }
        .task {
            if !store.isQASeeded {
                CoucouNotificationManager.shared.requestAuthorizationIfNeeded()
                CoucouNotificationManager.shared.scheduleBackgroundRefresh()
                await store.runForegroundAutoSyncLoop()
            }
        }
        .onChange(of: scenePhase) { _, phase in
            guard !store.isQASeeded else { return }
            if phase == .active {
                Task { await store.syncAll() }
            } else if phase == .background {
                CoucouNotificationManager.shared.scheduleBackgroundRefresh()
            }
        }
    }
}

struct CoucouHomeView: View {
    @Bindable var store: CoucouAppStore
    @State private var showSetupSheet = false
    @State private var showJoinInviteSheet = false
    @State private var contactPendingDelete: FamilyContactItem?

    private var unreadSummaryText: String {
        let total = store.totalUnreadCount
        if total == 0 {
            return store.conversations.count == 1
                ? "Votre boîte familiale est à jour"
                : "\(store.conversations.count) boîtes familiales à jour"
        } else if total == 1 {
            return "1 nouveau message vocal à écouter"
        } else {
            return "\(total) nouveaux messages vocaux à écouter"
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                if store.conversations.isEmpty {
                    emptyHomeHero
                } else {
                    homeBrandHeader

                    LazyVStack(spacing: 14) {
                        ForEach(Array(store.conversations.enumerated()), id: \.element.id) { index, contact in
                            let isAdminBox = store.managedBoxes.contains(where: { $0.id == contact.id })
                            NavigationLink {
                                ConversationView(store: store, contactID: contact.id)
                            } label: {
                                CoucouConversationCard(contact: contact, isAdminBox: isAdminBox)
                            }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("helvet.home.card.\(index)")
                            .contextMenu {
                                Button(role: .destructive) {
                                    contactPendingDelete = contact
                                } label: {
                                    Label("Retirer de cet iPhone", systemImage: "trash")
                                }
                            }
                        }
                    }

                    Text("Coucou \(store.appVersionLabel) • 100 % privé, sans serveur")
                        .font(.caption)
                        .foregroundStyle(CoucouTheme.inkTertiary)
                        .frame(maxWidth: .infinity, alignment: .center)
                        .padding(.top, 12)
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 12)
            .padding(.bottom, 32)
        }
        .background(CoucouTheme.canvas.ignoresSafeArea())
        .navigationBarTitleDisplayMode(.inline)
        .refreshable {
            await store.syncAll()
        }
        .task {
            await store.syncAll()
        }
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                HStack(spacing: 9) {
                    CoucouBrandMarkView(size: 24)
                    Text("Coucou")
                        .font(.title3.bold())
                        .fontDesign(.rounded)
                        .foregroundStyle(CoucouTheme.inkPrimary)
                }
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isHeader)
            }

            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button {
                        showSetupSheet = true
                    } label: {
                        Label("Installer une nouvelle boîte", systemImage: "radio.fill")
                    }
                    Button {
                        showJoinInviteSheet = true
                    } label: {
                        Label("Rejoindre avec une invitation (QR ou lien)", systemImage: "qrcode.viewfinder")
                    }
                } label: {
                    Image(systemName: "plus.circle.fill")
                        .font(.title3)
                        .foregroundStyle(CoucouTheme.talkRedGlyph)
                        .frame(minWidth: 44, minHeight: 44)
                }
                .accessibilityLabel("Ajouter une boîte ou une invitation")
                .accessibilityIdentifier("helvet.home.addMenu")
            }
        }
        .confirmationDialog(
            "Retirer « \(contactPendingDelete?.name ?? "") » de cet iPhone ?",
            isPresented: Binding(
                get: { contactPendingDelete != nil },
                set: { if !$0 { contactPendingDelete = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button("Retirer", role: .destructive) {
                if let target = contactPendingDelete {
                    store.removeConversation(contactID: target.id)
                }
                contactPendingDelete = nil
            }
            Button("Annuler", role: .cancel) {
                contactPendingDelete = nil
            }
        } message: {
            Text("Vous pourrez toujours rejoindre cette boîte à nouveau avec une invitation.")
        }
        .sheet(isPresented: $showSetupSheet) {
            BoxSetupWizardView(store: store, ownerName: store.userFirstName.isEmpty ? "Parent" : store.userFirstName)
        }
        .sheet(isPresented: $showJoinInviteSheet) {
            JoinInviteSheet(
                store: store,
                relativeName: store.userFirstName.isEmpty ? "Parent" : store.userFirstName
            )
        }
    }

    // MARK: - Generous Branded Header

    private var homeBrandHeader: some View {
        HStack(spacing: 16) {
            CoucouHeroEmblem(size: 56)

            VStack(alignment: .leading, spacing: 4) {
                Text(store.userFirstName.isEmpty ? "Vos messages" : "Bonjour \(store.userFirstName)")
                    .font(.title2.bold())
                    .fontDesign(.rounded)
                    .foregroundStyle(CoucouTheme.inkPrimary)
                Text(unreadSummaryText)
                    .font(.subheadline)
                    .foregroundStyle(
                        store.totalUnreadCount > 0 ? CoucouTheme.listenGreenGlyph : CoucouTheme.inkSecondary
                    )
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
    }

    // MARK: - Generous Empty State

    private var emptyHomeHero: some View {
        VStack(spacing: 22) {
            CoucouHeroEmblem(size: 88)
                .padding(.top, 28)

            VStack(spacing: 8) {
                Text("Aucune boîte connectée")
                    .font(.title2.bold())
                    .fontDesign(.rounded)
                    .foregroundStyle(CoucouTheme.inkPrimary)
                Text("Installez votre boîte Coucou ou scannez l’invitation envoyée par un parent pour échanger vos premiers vocaux.")
                    .font(.body)
                    .foregroundStyle(CoucouTheme.inkSecondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }

            VStack(spacing: 12) {
                Button {
                    showSetupSheet = true
                } label: {
                    Label("Installer une nouvelle boîte", systemImage: "radio.fill")
                        .font(.headline)
                        .fontDesign(.rounded)
                        .foregroundStyle(.white)
                        .frame(maxWidth: .infinity, minHeight: 54)
                        .background(CoucouTheme.talkRedFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                }
                .buttonStyle(.plain)

                Button {
                    showJoinInviteSheet = true
                } label: {
                    Label("Rejoindre avec une invitation", systemImage: "qrcode.viewfinder")
                        .font(.headline)
                        .fontDesign(.rounded)
                        .foregroundStyle(CoucouTheme.inkPrimary)
                        .frame(maxWidth: .infinity, minHeight: 54)
                        .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 16, style: .continuous)
                                .stroke(CoucouTheme.hairline, lineWidth: 1)
                        )
                }
                .buttonStyle(.plain)
            }
            .padding(.top, 4)

            Text("Coucou \(store.appVersionLabel) • 100 % privé, sans serveur")
                .font(.caption)
                .foregroundStyle(CoucouTheme.inkTertiary)
                .padding(.top, 12)
        }
        .padding(.horizontal, 8)
    }
}

private struct CoucouConversationCard: View {
    let contact: FamilyContactItem
    let isAdminBox: Bool

    var body: some View {
        HStack(spacing: 14) {
            CoucouHaloAvatar(
                name: contact.name,
                color: contact.color,
                secondaryColor: contact.secondaryColor,
                size: 56,
                hasUnread: contact.unreadCount > 0
            )

            VStack(alignment: .leading, spacing: 5) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(contact.name)
                        .font(.headline)
                        .fontDesign(.rounded)
                        .foregroundStyle(CoucouTheme.inkPrimary)
                        .lineLimit(1)

                    Spacer(minLength: 4)

                    if let last = contact.messages.last {
                        Text(last.createdAt, style: .time)
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(CoucouTheme.inkTertiary)
                    }
                }

                HStack(spacing: 8) {
                    if !contact.isOnline {
                        Label("Hors ligne", systemImage: "wifi.slash")
                            .font(.subheadline)
                            .foregroundStyle(CoucouTheme.statusOffline)
                    } else if let last = contact.messages.last {
                        let d = max(1, last.durationSeconds)
                        let durText = "\(d / 60):\(String(format: "%02d", d % 60))"
                        Label(
                            last.isIncoming
                                ? "Vocal reçu • \(durText)"
                                : "Vocal envoyé • \(durText)",
                            systemImage: last.isIncoming ? "waveform" : "arrow.up.circle.fill"
                        )
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(
                            contact.unreadCount > 0 ? CoucouTheme.inkPrimary : CoucouTheme.inkSecondary
                        )
                        .lineLimit(1)
                    } else {
                        Text("Prêt pour un premier coucou")
                            .font(.subheadline)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .lineLimit(1)
                    }

                    Spacer(minLength: 4)

                    if contact.unreadCount > 0 {
                        Text("\(contact.unreadCount)")
                            .font(.caption.bold().monospacedDigit())
                            .foregroundStyle(.white)
                            .padding(.horizontal, 9)
                            .padding(.vertical, 4)
                            .background(CoucouTheme.listenGreenFill, in: Capsule())
                    } else {
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(CoucouTheme.inkTertiary)
                    }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 15)
        .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .stroke(
                    contact.unreadCount > 0
                        ? CoucouTheme.listenGreenFill.opacity(0.42)
                        : CoucouTheme.hairline,
                    lineWidth: contact.unreadCount > 0 ? 1.5 : 1
                )
        )
        .accessibilityElement(children: .combine)
        .accessibilityHint(isAdminBox ? "Ouvrir la conversation et les réglages de la boîte" : "Ouvrir la conversation")
    }
}
