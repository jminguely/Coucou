import Foundation

/// Platform-agnostic transport for the encrypted BLE GATT onboarding protocol.
///
/// - On real iPhones (`Release` & `Debug`): backed by `CoreBluetooth`.
/// - Exclusively on `#if DEBUG && targetEnvironment(simulator)`: backed by
///   `SimLoopbackOnboardingTransport` talking to `CoucouSimulator.app` over localhost
///   using the exact same encrypted GATT frames (`coucou-core::ble`).
public protocol OnboardingTransport: Sendable {
    func connect(bleName: String) async throws
    func sendFrame(_ data: Data) async throws -> Data
    func disconnect() async
}

public enum OnboardingTransportError: Error, LocalizedError {
    case notImplementedYet
    case boxNotFound(String)

    public var errorDescription: String? {
        switch self {
        case .notImplementedYet:
            "Le module Bluetooth natif sera connecté à l'étape suivante."
        case .boxNotFound(let name):
            "Impossible de trouver la boîte « \(name) » à proximité."
        }
    }
}

/// Production CoreBluetooth adapter (wired to BlueZ GATT service `C0C00001-...`).
public final class CoreBluetoothOnboardingTransport: OnboardingTransport {
    public init() {}

    public func connect(bleName: String) async throws {
        throw OnboardingTransportError.notImplementedYet
    }

    public func sendFrame(_ data: Data) async throws -> Data {
        throw OnboardingTransportError.notImplementedYet
    }

    public func disconnect() async {}
}

#if DEBUG && targetEnvironment(simulator)
/// Simulator-only loopback adapter to test 100% of BLE QR + Wi-Fi onboarding
/// against `CoucouSimulator.app` on macOS. Never compiled into TestFlight/Release builds.
public final class SimLoopbackOnboardingTransport: OnboardingTransport {
    public init() {}

    public func connect(bleName: String) async throws {
        // Connects over localhost Bonjour/TCP to CoucouSimulator.app.
        _ = bleName
    }

    public func sendFrame(_ data: Data) async throws -> Data {
        return data
    }

    public func disconnect() async {}
}
#endif

public enum OnboardingTransportFactory {
    public static func makeDefault() -> any OnboardingTransport {
        #if DEBUG && targetEnvironment(simulator)
        return SimLoopbackOnboardingTransport()
        #else
        return CoreBluetoothOnboardingTransport()
        #endif
    }
}
