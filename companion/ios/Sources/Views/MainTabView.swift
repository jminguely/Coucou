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
                ? "Boîte familiale à jour"
                : "\(store.conversations.count) boîtes à jour"
        } else if total == 1 {
            return "1 nouveau message"
        } else {
            return "\(total) nouveaux messages"
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                if store.conversations.isEmpty {
                    emptyHomeHero
                } else {
                    homeHeader

                    LazyVStack(spacing: 14) {
                        ForEach(Array(store.conversations.enumerated()), id: \.element.id) { index, contact in
                            let isAdminBox = store.managedBoxes.contains(where: { $0.id == contact.id })
                            NavigationLink {
                                ConversationView(store: store, contactID: contact.id)
                            } label: {
                                CoucouConversationCard(contact: contact, isAdminBox: isAdminBox)
                            }
                            .buttonStyle(CoucouCardPressStyle())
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
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 14)
            .padding(.bottom, 28)
        }
        .background(CoucouTheme.canvas.ignoresSafeArea())
        .toolbar(.hidden, for: .navigationBar)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            homeFooter
        }
        .refreshable {
            await store.syncAll()
        }
        .task {
            await store.syncAll()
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

    // MARK: - Single-Row Helvet Home Header (Zero Duplicate Icon)

    private var homeHeader: some View {
        HStack(alignment: .center, spacing: 14) {
            CoucouHeroEmblem(size: 46)

            VStack(alignment: .leading, spacing: 2) {
                Text(store.userFirstName.isEmpty ? "Coucou" : "Bonjour \(store.userFirstName)")
                    .font(.title2.bold())
                    .fontDesign(.rounded)
                    .foregroundStyle(CoucouTheme.inkPrimary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.85)
                Text(unreadSummaryText)
                    .font(.subheadline.weight(store.totalUnreadCount > 0 ? .medium : .regular))
                    .foregroundStyle(
                        store.totalUnreadCount > 0 ? CoucouTheme.listenGreenGlyph : CoucouTheme.inkSecondary
                    )
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)

            Spacer(minLength: 8)

            addBoxMenuButton
        }
        .padding(.top, 2)
    }

    private var addBoxMenuButton: some View {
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
            Image(systemName: "plus")
                .font(.system(size: 18, weight: .bold))
                .foregroundStyle(.white)
                .frame(width: 44, height: 44)
                .background(CoucouTheme.listenGreenFill, in: Circle())
                .shadow(color: CoucouTheme.listenGreenFill.opacity(0.24), radius: 8, y: 3)
        }
        .accessibilityLabel("Ajouter une boîte ou une invitation")
        .accessibilityIdentifier("helvet.home.addMenu")
    }

    private var homeFooter: some View {
        HStack(spacing: 6) {
            Image(systemName: "lock.fill")
                .font(.caption2)
            Text("Coucou \(store.appVersionLabel) • 100 % privé, sans serveur")
                .font(.caption)
                .monospacedDigit()
        }
        .foregroundStyle(CoucouTheme.inkTertiary)
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
        .background(CoucouTheme.canvas.opacity(0.92))
    }

    // MARK: - Generous Empty State

    private var emptyHomeHero: some View {
        VStack(spacing: 24) {
            HStack {
                Text("Coucou")
                    .font(.title2.bold())
                    .fontDesign(.rounded)
                    .foregroundStyle(CoucouTheme.inkPrimary)
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                addBoxMenuButton
            }
            .padding(.top, 2)

            CoucouHeroEmblem(size: 84)
                .padding(.top, 24)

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
                        .frame(maxWidth: .infinity, minHeight: 52)
                        .background(CoucouTheme.listenGreenFill, in: Capsule())
                }
                .buttonStyle(.plain)

                Button {
                    showJoinInviteSheet = true
                } label: {
                    Label("Rejoindre avec une invitation", systemImage: "qrcode.viewfinder")
                        .font(.headline)
                        .fontDesign(.rounded)
                        .foregroundStyle(CoucouTheme.inkPrimary)
                        .frame(maxWidth: .infinity, minHeight: 52)
                        .background(CoucouTheme.surface, in: Capsule())
                }
                .buttonStyle(.plain)
            }
            .padding(.top, 4)
        }
    }
}

private struct CoucouCardPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.985 : 1.0)
            .opacity(configuration.isPressed ? 0.92 : 1.0)
            .animation(.easeOut(duration: 0.14), value: configuration.isPressed)
    }
}

private struct CoucouConversationCard: View {
    let contact: FamilyContactItem
    let isAdminBox: Bool

    private static let timeFormatter: DateFormatter = {
        let df = DateFormatter()
        df.locale = Locale(identifier: "fr_FR")
        df.dateStyle = .none
        df.timeStyle = .short
        return df
    }()

    private static let shortDateFormatter: DateFormatter = {
        let df = DateFormatter()
        df.locale = Locale(identifier: "fr_FR")
        df.setLocalizedDateFormatFromTemplate("d MMM")
        return df
    }()

    private func formattedTimestamp(_ date: Date) -> String {
        let cal = Calendar.current
        if cal.isDateInToday(date) {
            return Self.timeFormatter.string(from: date)
        } else if cal.isDateInYesterday(date) {
            return "Hier"
        } else {
            return Self.shortDateFormatter.string(from: date)
        }
    }

    var body: some View {
        HStack(spacing: 14) {
            CoucouHaloAvatar(
                name: contact.name,
                color: contact.color,
                secondaryColor: contact.secondaryColor,
                size: 58,
                hasUnread: contact.unreadCount > 0
            )

            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(contact.name)
                        .font(.headline)
                        .fontDesign(.rounded)
                        .foregroundStyle(CoucouTheme.inkPrimary)
                        .lineLimit(1)
                        .minimumScaleFactor(0.88)

                    Spacer(minLength: 4)

                    if let last = contact.messages.last {
                        Text(formattedTimestamp(last.createdAt))
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(
                                contact.unreadCount > 0 ? CoucouTheme.listenGreenGlyph : CoucouTheme.inkTertiary
                            )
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
                        HStack(spacing: 6) {
                            Image(systemName: last.isIncoming ? "waveform" : "arrow.up.circle.fill")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(
                                    contact.unreadCount > 0 ? CoucouTheme.listenGreenGlyph : CoucouTheme.inkTertiary
                                )
                            Text(
                                contact.unreadCount > 0
                                    ? "Nouveau vocal • \(durText)"
                                    : (last.isIncoming ? "Vocal reçu • \(durText)" : "Vocal envoyé • \(durText)")
                            )
                            .font(.subheadline.weight(contact.unreadCount > 0 ? .medium : .regular).monospacedDigit())
                            .foregroundStyle(
                                contact.unreadCount > 0 ? CoucouTheme.inkPrimary : CoucouTheme.inkSecondary
                            )
                            .lineLimit(1)
                        }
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
        .padding(.vertical, 16)
        .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 22, style: .continuous)
                .stroke(
                    contact.unreadCount > 0 ? CoucouTheme.listenGreenFill.opacity(0.45) : Color.clear,
                    lineWidth: 1.5
                )
        )
        .accessibilityElement(children: .combine)
        .accessibilityHint(isAdminBox ? "Ouvrir la conversation et les réglages de la boîte" : "Ouvrir la conversation")
    }
}
