import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// First-launch zero-account welcome screen with generous Helvet vector cuckoo-clock branding
/// and crystal-clear entry points for a first parent, second parent, or invited relative.
struct OnboardingWelcomeView: View {
    @Bindable var store: CoucouAppStore
    @State private var firstName: String = ""
    @State private var showNameHint = false
    @State private var showBoxSetup = false
    @State private var showJoinInvite = false
    @FocusState private var nameFocused: Bool

    private var trimmedName: String {
        firstName.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 26) {
                    VStack(alignment: .leading, spacing: 16) {
                        CoucouHeroEmblem(size: 84)

                        Text("Bienvenue sur Coucou")
                            .font(.largeTitle.bold())
                            .fontDesign(.rounded)
                            .foregroundStyle(CoucouTheme.inkPrimary)
                            .accessibilityIdentifier("helvet.onboarding.welcome")

                        Text("Des messages vocaux doux et chiffrés, directement entre vos téléphones et les boîtes de la famille. Sans compte et sans serveur.")
                            .font(.body)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.top, 16)

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Comment vos enfants vous appellent ?")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(CoucouTheme.inkPrimary)

                        TextField("Ex. Maman, Papa, Mamie, Tonton…", text: $firstName)
                            .textContentType(.givenName)
                            .focused($nameFocused)
                            .onChange(of: firstName) { _, newValue in
                                if !newValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                    showNameHint = false
                                }
                            }
                            .padding(.horizontal, 16)
                            .padding(.vertical, 15)
                            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 14, style: .continuous)
                                    .stroke(showNameHint ? CoucouTheme.talkRedGlyph : CoucouTheme.hairline, lineWidth: showNameHint ? 1.5 : 1)
                            )

                        if showNameHint {
                            Text("Indiquez votre prénom ou surnom pour continuer.")
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                        }
                    }

                    VStack(spacing: 14) {
                        Button {
                            if trimmedName.isEmpty {
                                showNameHint = true
                                nameFocused = true
                            } else {
                                showBoxSetup = true
                            }
                        } label: {
                            HStack(spacing: 14) {
                                Image(systemName: "radio.fill")
                                    .font(.title3.weight(.semibold))
                                    .frame(width: 44, height: 44)
                                    .background(Color.white.opacity(0.22), in: Circle())

                                VStack(alignment: .leading, spacing: 3) {
                                    Text("Installer une nouvelle boîte")
                                        .font(.headline)
                                        .fontDesign(.rounded)
                                    Text("Vous avez une boîte Coucou neuve à brancher devant vous")
                                        .font(.footnote)
                                        .opacity(0.92)
                                        .fixedSize(horizontal: false, vertical: true)
                                }

                                Spacer(minLength: 4)

                                Image(systemName: "chevron.right")
                                    .font(.subheadline.weight(.semibold))
                            }
                            .foregroundStyle(.white)
                            .padding(18)
                            .frame(maxWidth: .infinity, minHeight: 76)
                            .background(CoucouTheme.talkRedFill, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        }
                        .buttonStyle(.plain)

                        Button {
                            if trimmedName.isEmpty {
                                showNameHint = true
                                nameFocused = true
                            } else {
                                showJoinInvite = true
                            }
                        } label: {
                            HStack(spacing: 14) {
                                Image(systemName: "qrcode.viewfinder")
                                    .font(.title3.weight(.semibold))
                                    .foregroundStyle(CoucouTheme.listenGreenGlyph)
                                    .frame(width: 44, height: 44)
                                    .background(CoucouTheme.surfaceSubtle, in: Circle())

                                VStack(alignment: .leading, spacing: 3) {
                                    Text("Rejoindre une boîte existante")
                                        .font(.headline)
                                        .fontDesign(.rounded)
                                        .foregroundStyle(CoucouTheme.inkPrimary)
                                    Text("Autre parent, Mamie, Papi ou proche avec un QR code ou un lien")
                                        .font(.footnote)
                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }

                                Spacer(minLength: 4)

                                Image(systemName: "chevron.right")
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(CoucouTheme.inkTertiary)
                            }
                            .padding(18)
                            .frame(maxWidth: .infinity, minHeight: 76)
                            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 18, style: .continuous)
                                    .stroke(CoucouTheme.hairline, lineWidth: 1)
                            )
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(24)
            }
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .sheet(isPresented: $showBoxSetup) {
                BoxSetupWizardView(store: store, ownerName: trimmedName)
            }
            .sheet(isPresented: $showJoinInvite) {
                JoinInviteSheet(store: store, relativeName: trimmedName)
            }
        }
    }
}

struct JoinInviteSheet: View {
    @Bindable var store: CoucouAppStore
    let relativeName: String
    @Environment(\.dismiss) private var dismiss
    @State private var inviteLink = ""
    @State private var showCameraScanner = false
    @State private var isPairing = false
    @State private var errorMessage: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    HStack(spacing: 12) {
                        CoucouBrandMarkView(size: 30)
                        Text("Rejoindre une boîte")
                            .font(.title2.bold())
                            .fontDesign(.rounded)
                            .foregroundStyle(CoucouTheme.inkPrimary)
                    }

                    Text("Scannez le QR code d’invitation ou collez le lien envoyé par le parent qui a installé la boîte.")
                        .font(.subheadline)
                        .foregroundStyle(CoucouTheme.inkSecondary)
                        .fixedSize(horizontal: false, vertical: true)

                    VStack(alignment: .leading, spacing: 10) {
                        Label {
                            Text("Demandez au parent d’ouvrir la boîte → Réglages (⚙️) → « Inviter un proche ou un autre parent ».")
                                .font(.footnote)
                                .foregroundStyle(CoucouTheme.inkSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                        } icon: {
                            Image(systemName: "1.circle.fill")
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                        }

                        Label {
                            Text("La boîte doit être branchée sur secteur pendant ces quelques secondes de connexion sécurisée.")
                                .font(.footnote)
                                .foregroundStyle(CoucouTheme.inkSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                        } icon: {
                            Image(systemName: "2.circle.fill")
                                .foregroundStyle(CoucouTheme.listenGreenGlyph)
                        }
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
                        Task { await acceptInvite() }
                    } label: {
                        HStack(spacing: 8) {
                            if isPairing { ProgressView().tint(.white) }
                            Text(isPairing ? "Connexion sécurisée à la boîte…" : "Rejoindre cette boîte")
                                .font(.headline)
                                .fontDesign(.rounded)
                        }
                        .foregroundStyle(.white)
                        .frame(maxWidth: .infinity, minHeight: 54)
                        .background(CoucouTheme.listenGreenFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .disabled(inviteLink.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isPairing)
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
                    title: "QR d’invitation",
                    subtitle: "Scannez le QR code d’invitation.",
                    expectedPrefix: "coucou://invite/v1?"
                ) { scanned in
                    inviteLink = scanned
                    errorMessage = nil
                }
            }
        }
    }

    private func acceptInvite() async {
        errorMessage = nil
        isPairing = true
        defer { isPairing = false }
        do {
            try await store.acceptRealInviteURI(relativeName: relativeName, rawInviteURI: inviteLink)
            dismiss()
        } catch {
            errorMessage = error.coucouFriendlyMessage
        }
    }
}
