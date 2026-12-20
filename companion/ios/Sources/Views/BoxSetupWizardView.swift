import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// 5-step zero-jargon Box Setup Wizard (`PRODUCT.md` Journey 2 — < 3 min to first "Coucou!").
/// When running on iOS Simulator (`#if DEBUG && targetEnvironment(simulator)`), connects LIVE
/// to `CoucouSimulator.app` using the pasted Setup QR code so the iPhone is really enrolled!
struct BoxSetupWizardView: View {
    @Bindable var store: CoucouAppStore
    let ownerName: String

    @Environment(\.dismiss) private var dismiss
    @State private var step = 1
    @State private var qrInput = ""
    @State private var selectedWifi = "Maison-Famille-2.4G"
    @State private var wifiPassword = ""
    @State private var boxName = "Boîte de Léo"
    @State private var sentTestVoice = false

    @State private var isConnecting = false
    @State private var errorMessage: String?
    @State private var connectedSimPort: Int?
    @State private var enrolledPeerNodeIdHex: String?
    @State private var parsedQrSecret: String?

    private let simulatedNetworks = ["Maison-Famille-2.4G", "Livebox-Salon"]

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 20) {
                if let errorMessage {
                    HStack(spacing: 10) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(CoucouTheme.talkRedGlyph)
                        Text(errorMessage)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(CoucouTheme.inkPrimary)
                        Spacer()
                    }
                    .padding(12)
                    .background(CoucouTheme.talkRedFill.opacity(0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }

                switch step {
                case 1:
                    Text("Brancher la boîte Coucou")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text("Branchez la boîte sur secteur. Dès que l’anneau lumineux respire en bleu, appuyez sur Continuer.")
                        .foregroundStyle(CoucouTheme.inkSecondary)

                    LiveLedRingPreview(
                        ringColor: CoucouTheme.bleBlue,
                        centerSymbol: "powerplug.fill",
                        caption: "L’anneau bleu indique que la boîte attend son premier réglage."
                    )

                    DisclosureGroup("L’anneau ne devient pas bleu ?") {
                        Text("Maintenez les deux boutons Rouge et Vert ensemble pendant 5 secondes pour activer le mode réglage pendant 3 minutes.")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .padding(.top, 6)
                    }
                    .font(.subheadline.weight(.medium))

                    Spacer()
                    primaryButton("L’anneau est bleu — Continuer") {
                        errorMessage = nil
                        step = 2
                    }

                case 2:
                    Text("Scanner le QR sous la boîte")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text("Retournez la boîte et scannez le QR code imprimé dessous. La connexion Bluetooth sécurisée se fait automatiquement.")
                        .foregroundStyle(CoucouTheme.inkSecondary)

                    #if DEBUG && targetEnvironment(simulator)
                    VStack(alignment: .leading, spacing: 10) {
                        Label("Mode Simulateur : collez le QR copié depuis CoucouSimulator.app", systemImage: "hammer.fill")
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(CoucouTheme.bleBlue)
                        TextField("coucou://setup/v1?ble=…", text: $qrInput)
                            .textFieldStyle(.roundedBorder)
                            .font(.caption.monospaced())
                        Button {
                            if let clip = UIPasteboard.general.string {
                                qrInput = clip
                                errorMessage = nil
                            }
                        } label: {
                            Label("Coller depuis le presse-papiers", systemImage: "doc.on.clipboard")
                                .font(.footnote.weight(.semibold))
                        }
                        .buttonStyle(.bordered)
                    }
                    .padding(14)
                    .background(CoucouTheme.surfaceSubtle, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    #endif

                    Spacer()
                    primaryButton("Connexion Bluetooth sécurisée") {
                        validateQrAndProceed()
                    }

                case 3:
                    Text("Connecter au Wi-Fi de la maison")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text("Choisissez le réseau Wi-Fi 2,4 GHz vu par la boîte.")
                        .foregroundStyle(CoucouTheme.inkSecondary)

                    Picker("Réseau Wi-Fi", selection: $selectedWifi) {
                        ForEach(simulatedNetworks, id: \.self) { ssid in
                            Text(ssid).tag(ssid)
                        }
                    }
                    .pickerStyle(.inline)
                    .frame(maxHeight: 110)

                    SecureField("Mot de passe Wi-Fi (8 car. min)", text: $wifiPassword)
                        .padding(14)
                        .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(CoucouTheme.hairline))

                    Text("Astuce : le Raspberry Pi 3B utilise uniquement la bande Wi-Fi 2,4 GHz.")
                        .font(.caption)
                        .foregroundStyle(CoucouTheme.inkTertiary)

                    Spacer()
                    primaryButton(isConnecting ? "Connexion en cours…" : "Connecter la boîte") {
                        Task { await enrollLiveOrMock() }
                    }
                    .disabled(wifiPassword.count < 4 || isConnecting)

                case 4:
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

                    Spacer()
                    primaryButton("Continuer") {
                        step = 5
                    }
                    .disabled(boxName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)

                default:
                    Text("Envoyez votre premier coucou !")
                        .font(.title2.bold())
                        .fontDesign(.rounded)
                    Text("Appuyez sur le bouton rouge pour envoyer un petit bonjour à \(boxName). Vous l’entendrez sonner tout de suite sur la boîte.")
                        .foregroundStyle(CoucouTheme.inkSecondary)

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

                    Spacer()
                    primaryButton("Terminer l’installation") {
                        store.completeBoxSetup(
                            ownerName: ownerName,
                            boxName: boxName,
                            wifiSsid: selectedWifi,
                            sentFirstTestVoice: sentTestVoice,
                            simPort: connectedSimPort,
                            myPeerNodeIdHex: enrolledPeerNodeIdHex
                        )
                        dismiss()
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

    private func validateQrAndProceed() {
        errorMessage = nil
        #if DEBUG && targetEnvironment(simulator)
        if !qrInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            guard let parsed = SimBoxBridgeClient.parseSetupQr(qrInput) else {
                errorMessage = "QR code invalide. Copiez le QR dans CoucouSimulator.app puis collez-le ici."
                return
            }
            connectedSimPort = parsed.simPort
            parsedQrSecret = parsed.secretB64
        }
        #endif
        step = 3
    }

    private func enrollLiveOrMock() async {
        errorMessage = nil
        #if DEBUG && targetEnvironment(simulator)
        if let port = connectedSimPort, let secret = parsedQrSecret {
            isConnecting = true
            defer { isConnecting = false }
            do {
                let res = try await SimBoxBridgeClient.enroll(
                    port: port,
                    qrSecretB64: secret,
                    adminName: ownerName,
                    wifiSsid: selectedWifi,
                    wifiPass: wifiPassword,
                    boxName: boxName
                )
                enrolledPeerNodeIdHex = res.peer_node_id_hex
                boxName = res.box_name
                step = 4
            } catch {
                errorMessage = error.localizedDescription
            }
            return
        }
        #endif
        step = 4
    }

    private func sendFirstTestVoice() async {
        #if DEBUG && targetEnvironment(simulator)
        if let port = connectedSimPort, let peer = enrolledPeerNodeIdHex {
            try? await SimBoxBridgeClient.sendVoice(port: port, peerNodeIdHex: peer, durationMs: 3_000)
        }
        #endif
        sentTestVoice = true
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
