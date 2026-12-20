import SwiftUI

/// First-launch zero-account welcome screen (`PRODUCT.md` Journey 1).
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
                VStack(alignment: .leading, spacing: 28) {
                    VStack(alignment: .leading, spacing: 14) {
                        CoucouRingBadge()
                        Text("Bienvenue sur Coucou")
                            .font(.largeTitle.bold())
                            .fontDesign(.rounded)
                            .foregroundStyle(CoucouTheme.inkPrimary)
                        Text("Vos messages vocaux restent uniquement dans votre famille, sur vos boîtes et vos téléphones. Aucun compte, aucun serveur.")
                            .font(.body)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.top, 12)

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Votre prénom")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(CoucouTheme.inkPrimary)
                        TextField("Ex. Maman, Tonton, Mamie…", text: $firstName)
                            .textContentType(.givenName)
                            .focused($nameFocused)
                            .onChange(of: firstName) { _, newValue in
                                if !newValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                    showNameHint = false
                                }
                            }
                            .padding(.horizontal, 16)
                            .padding(.vertical, 14)
                            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .stroke(showNameHint ? CoucouTheme.talkRedGlyph : CoucouTheme.hairline, lineWidth: showNameHint ? 1.5 : 1)
                            )
                        if showNameHint {
                            Text("Indiquez d’abord votre prénom pour continuer.")
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                        }
                    }

                    VStack(spacing: 12) {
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
                                    .frame(width: 40, height: 40)
                                    .background(Color.white.opacity(0.22), in: Circle())
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Installer une nouvelle boîte")
                                        .font(.headline)
                                        .fontDesign(.rounded)
                                    Text("Brancher, scanner le QR et connecter au Wi-Fi")
                                        .font(.footnote)
                                        .opacity(0.92)
                                }
                                Spacer()
                                Image(systemName: "chevron.right")
                                    .font(.subheadline.weight(.semibold))
                            }
                            .foregroundStyle(.white)
                            .padding(16)
                            .frame(maxWidth: .infinity, minHeight: 68)
                            .background(CoucouTheme.talkRedFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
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
                                    .frame(width: 40, height: 40)
                                    .background(CoucouTheme.surfaceSubtle, in: Circle())
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("J’ai reçu une invitation")
                                        .font(.headline)
                                        .fontDesign(.rounded)
                                        .foregroundStyle(CoucouTheme.inkPrimary)
                                    Text("Scanner un QR code ou ouvrir un lien familial")
                                        .font(.footnote)
                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                }
                                Spacer()
                                Image(systemName: "chevron.right")
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(CoucouTheme.inkTertiary)
                            }
                            .padding(16)
                            .frame(maxWidth: .infinity, minHeight: 68)
                            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 16, style: .continuous)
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

private struct JoinInviteSheet: View {
    @Bindable var store: CoucouAppStore
    let relativeName: String
    @Environment(\.dismiss) private var dismiss
    @State private var inviteLink = ""

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 20) {
                Text("Rejoindre une famille")
                    .font(.title2.bold())
                    .fontDesign(.rounded)
                Text("Scannez le QR code affiché sur le téléphone du parent ou collez le lien d’invitation reçu.")
                    .foregroundStyle(CoucouTheme.inkSecondary)

                TextField("coucou://invite/v1?p=…", text: $inviteLink)
                    .padding(14)
                    .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(CoucouTheme.hairline))

                Spacer()

                Button {
                    store.completeJoinAsRelative(relativeName: relativeName, inviterBoxName: "Boîte de Léo")
                    dismiss()
                } label: {
                    Text("Accepter l’invitation")
                        .font(.headline)
                        .fontDesign(.rounded)
                        .foregroundStyle(.white)
                        .frame(maxWidth: .infinity, minHeight: 52)
                        .background(CoucouTheme.listenGreenFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                }
                .buttonStyle(.plain)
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

private struct CoucouRingBadge: View {
    var body: some View {
        ZStack {
            ForEach(0..<12, id: \.self) { index in
                let angle = Angle.degrees(Double(index) * 30.0)
                let color = CoucouContactColor.allCases[index % CoucouContactColor.allCases.count].uiColor
                Circle()
                    .fill(color)
                    .frame(width: 6, height: 6)
                    .offset(y: -22)
                    .rotationEffect(angle)
            }
            HStack(spacing: 4) {
                Circle()
                    .fill(CoucouTheme.talkRedFill)
                    .frame(width: 12, height: 12)
                Circle()
                    .fill(CoucouTheme.listenGreenFill)
                    .frame(width: 12, height: 12)
            }
        }
        .frame(width: 56, height: 56)
        .accessibilityHidden(true)
    }
}
