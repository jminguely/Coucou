import Foundation
import Security

/// Manages a per-device 256-bit secret in the iOS Keychain (`AfterFirstUnlockThisDeviceOnly`,
/// never synced to iCloud) and hardens the local `Application Support/Coucou` directory against
/// iCloud/Finder backups while preserving background-refresh accessibility.
enum CoucouKeychain {
    private static let service = "ch.helvet.coucou.ios.atrest"
    private static let account = "device-hardware-secret-v1"

    /// Excludes `dir` from iCloud/Finder backups and sets `completeUntilFirstUserAuthentication`
    /// file protection (encrypted at rest before first unlock, readable during `BGAppRefreshTask`).
    static func hardenDataDirectory(_ dir: URL) {
        var mutableDir = dir
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? mutableDir.setResourceValues(values)

        #if os(iOS)
        try? FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: dir.path
        )
        #endif
    }

    /// Returns a Keychain-backed per-device secret for `CoucouStore` at-rest key derivation.
    /// Existing installations whose `identity/device.key` was created before Keychain adoption
    /// keep `"apple-companion"` seamlessly so existing encrypted inbox blobs remain readable.
    static func resolveHardwareSecret(dataDirectoryURL: URL) -> String {
        if let existing = readSecret() {
            return existing
        }

        // Preserve backwards compatibility for already-provisioned installs without data loss.
        let legacyKeyFile = dataDirectoryURL.appendingPathComponent("identity/device.key")
        if FileManager.default.fileExists(atPath: legacyKeyFile.path) {
            return "apple-companion"
        }

        var bytes = [UInt8](repeating: 0, count: 32)
        let status = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        guard status == errSecSuccess else {
            return "apple-companion"
        }
        let hexSecret = bytes.map { String(format: "%02x", $0) }.joined()
        if saveSecret(hexSecret) {
            return hexSecret
        }
        return "apple-companion"
    }

    /// Deletes the stored Keychain secret (used during explicit full local data wipe).
    static func clearSecret() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(query as CFDictionary)
    }

    private static func readSecret() -> String? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        guard status == errSecSuccess,
              let data = result as? Data,
              let str = String(data: data, encoding: .utf8),
              !str.isEmpty else {
            return nil
        }
        return str
    }

    private static func saveSecret(_ value: String) -> Bool {
        guard let data = value.data(using: .utf8) else { return false }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(query as CFDictionary)

        var attrs = query
        attrs[kSecValueData as String] = data
        attrs[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        return SecItemAdd(attrs as CFDictionary, nil) == errSecSuccess
    }
}
