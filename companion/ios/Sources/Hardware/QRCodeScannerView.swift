@preconcurrency import AVFoundation
import SwiftUI

/// Live `AVFoundation` QR code camera scanner for physical iPhones (`coucou://setup/v1?...`
/// and `coucou://invite/v1?...`), requesting camera access strictly just-in-time.
struct QRCodeScannerSheet: View {
    let title: String
    let subtitle: String
    let expectedPrefix: String
    let onScanned: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var permissionState: PermissionState = .checking
    @State private var scanError: String?

    enum PermissionState {
        case checking
        case authorized
        case denied
        case unavailable
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 20) {
                Text(subtitle)
                    .font(.subheadline)
                    .foregroundStyle(CoucouTheme.inkSecondary)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 24)

                Group {
                    switch permissionState {
                    case .checking:
                        ProgressView("Préparation de la caméra…")
                            .frame(maxWidth: .infinity, minHeight: 300)
                    case .authorized:
                        ZStack {
                            CameraQRPreviewRepresentable { code in
                                handleCode(code)
                            }
                            .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))

                            RoundedRectangle(cornerRadius: 18, style: .continuous)
                                .stroke(Color.white.opacity(0.9), lineWidth: 3)
                                .frame(width: 220, height: 220)
                        }
                        .frame(maxWidth: .infinity)
                        .frame(height: 340)
                        .padding(.horizontal, 24)
                    case .denied:
                        VStack(spacing: 14) {
                            Image(systemName: "camera.fill")
                                .font(.largeTitle)
                                .foregroundStyle(CoucouTheme.statusOffline)
                            Text("Accès à la caméra refusé")
                                .font(.headline)
                                .fontDesign(.rounded)
                            Text("Autorisez la caméra dans Réglages > Coucou pour scanner le QR code.")
                                .font(.footnote)
                                .foregroundStyle(CoucouTheme.inkSecondary)
                                .multilineTextAlignment(.center)
                            if let url = URL(string: UIApplication.openSettingsURLString) {
                                Link("Ouvrir les Réglages", destination: url)
                                    .buttonStyle(.borderedProminent)
                                    .tint(CoucouTheme.talkRedFill)
                            }
                        }
                        .padding(24)
                    case .unavailable:
                        VStack(spacing: 12) {
                            Image(systemName: "video.slash.fill")
                                .font(.largeTitle)
                                .foregroundStyle(CoucouTheme.inkTertiary)
                            Text("Caméra non disponible sur cet appareil (Simulateur).")
                                .font(.footnote)
                                .foregroundStyle(CoucouTheme.inkSecondary)
                        }
                        .padding(24)
                    }
                }

                if let scanError {
                    Text(scanError)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(CoucouTheme.talkRedGlyph)
                        .padding(.horizontal, 24)
                }

                Spacer()
            }
            .padding(.top, 12)
            .background(CoucouTheme.canvas.ignoresSafeArea())
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Fermer") { dismiss() }
                }
            }
            .task {
                await checkCameraPermission()
            }
        }
    }

    private func checkCameraPermission() async {
        #if targetEnvironment(simulator)
        permissionState = .unavailable
        #else
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            permissionState = .authorized
        case .notDetermined:
            let granted = await AVCaptureDevice.requestAccess(for: .video)
            permissionState = granted ? .authorized : .denied
        default:
            permissionState = .denied
        }
        #endif
    }

    @discardableResult
    private func handleCode(_ code: String) -> Bool {
        guard code.hasPrefix(expectedPrefix) else {
            scanError = "Ce QR code ne correspond pas à Coucou."
            return false
        }
        let generator = UINotificationFeedbackGenerator()
        generator.notificationOccurred(.success)
        onScanned(code)
        dismiss()
        return true
    }
}

private struct CameraQRPreviewRepresentable: UIViewControllerRepresentable {
    let onDetected: (String) -> Bool

    func makeUIViewController(context: Context) -> QRScannerViewController {
        let vc = QRScannerViewController()
        vc.onDetected = onDetected
        return vc
    }

    func updateUIViewController(_ uiViewController: QRScannerViewController, context: Context) {}
}

private final class QRScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var onDetected: ((String) -> Bool)?
    private let session = AVCaptureSession()
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var hasDelivered = false
    private var lastRejectedAt: Date = .distantPast

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black

        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else {
            return
        }
        session.addInput(input)

        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: DispatchQueue.main)
        output.metadataObjectTypes = [.qr]

        let preview = AVCaptureVideoPreviewLayer(session: session)
        preview.videoGravity = .resizeAspectFill
        preview.frame = view.bounds
        view.layer.addSublayer(preview)
        previewLayer = preview
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        hasDelivered = false
        let captureSession = session
        DispatchQueue.global(qos: .userInitiated).async {
            if !captureSession.isRunning {
                captureSession.startRunning()
            }
        }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        let captureSession = session
        DispatchQueue.global(qos: .userInitiated).async {
            if captureSession.isRunning {
                captureSession.stopRunning()
            }
        }
    }

    nonisolated func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput metadataObjects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        guard let obj = metadataObjects.first as? AVMetadataMachineReadableCodeObject,
              let value = obj.stringValue else {
            return
        }
        Task { @MainActor [weak self] in
            guard let self, !self.hasDelivered else { return }
            if Date().timeIntervalSince(self.lastRejectedAt) < 1.2 {
                return
            }
            if self.onDetected?(value) == true {
                self.hasDelivered = true
            } else {
                self.lastRejectedAt = Date()
            }
        }
    }
}
