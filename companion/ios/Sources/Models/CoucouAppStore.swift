import Foundation
import Observation

extension Error {
    /// Extracts plain-French messages from Rust `FfiError` instead of UniFFI's default `String(reflecting:)`.
    public var coucouFriendlyMessage: String {
        if let ffi = self as? FfiError {
            switch ffi {
            case .Crypto(let message),
                 .Protocol(let message),
                 .Unauthorized(let message),
                 .Forbidden(let message),
                 .Storage(let message),
                 .Transport(let message),
                 .Internal(let message):
                return message
            case .RateLimited(let retryAfterSecs):
                return "Trop d’essais — réessayez dans \(retryAfterSecs) s."
            }
        }
        return localizedDescription
    }
}

public enum MessageDeliveryState: String, Sendable {
    case queued = "En attente"
    case received = "Reçu par la boîte"
    case played = "Écouté"
}

public struct VoiceMessageItem: Identifiable, Sendable {
    public let id: UUID
    public let isIncoming: Bool
    public let durationSeconds: Int
    public let createdAt: Date
    public let waveform: [CGFloat]
    public let pcmSamples: [Int16]
    public var deliveryState: MessageDeliveryState
    public var isUnread: Bool
}

public struct FamilyContactItem: Identifiable, Sendable {
    public let id: UUID
    public var peerNodeIdHex: String?
    public var irohAddrJson: String?
    public var name: String
    public var isBox: Bool
    public var color: CoucouContactColor
    public var secondaryColor: CoucouContactColor? = nil
    public var isOnline: Bool
    public var hasNfcCard: Bool
    public var cardUid: String?
    public var hasSpokenName: Bool
    public var isAdmin: Bool
    public var simPort: Int?
    public var myPeerNodeIdHex: String?
    public var messages: [VoiceMessageItem]

    public var unreadCount: Int {
        messages.filter { $0.isIncoming && $0.isUnread }.count
    }

    public var colorDisplayLabel: String {
        if let sec = secondaryColor, sec != color {
            return "\(color.frenchName) & \(sec.frenchName)"
        }
        return color.frenchName
    }
}

public struct ManagedCoucouBox: Identifiable, Sendable {
    public let id: UUID
    public var name: String
    public var wifiSsid: String
    public var isOnline: Bool
    public var firmwareVersion: String? = nil
    public var micStatus: String? = nil
    public var maxVolumePct: Double
    public var quietStartHour: Int
    public var quietStartMinute: Int
    public var quietEndHour: Int
    public var quietEndMinute: Int
    public var isQuietActive: Bool
    public var waitForReplyBeforeNext: Bool = false
    public var simPort: Int?
    public var myPeerNodeIdHex: String?
    public var contacts: [FamilyContactItem]
}

@MainActor
@Observable
public final class CoucouAppStore {
    public var userFirstName: String = ""
    public var hasCompletedOnboarding: Bool = false
    public var managedBoxes: [ManagedCoucouBox] = []
    public var conversations: [FamilyContactItem] = []
    public var lastSyncError: String?
    public var isQASeeded: Bool = false

    /// Human-readable iOS app version & build number (e.g. `v0.1.0 (build 5)`).
    public var appVersionLabel: String {
        let short = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.1.0"
        let build = (Bundle.main.infoDictionary?["CFBundleVersion"] as? String) ?? "1"
        return "v\(short) (build \(build))"
    }

    /// Live Rust `CoucouCompanionClient` (`iroh` 1.7 + SQLite WAL + E2EE).
    private var rustClient: CoucouCompanionClient?
    private var clientInitTask: Task<CoucouCompanionClient, Error>?
    private var isSyncing = false
    private var locallyPlayedIds: Set<UUID> = []
    private let defaults = UserDefaults.standard
    private let peerAddrsKey = "coucou.peerIrohAddrs.v1"
    private let userNameKey = "coucou.userFirstName.v1"
    private let deletedPeersKey = "coucou.deletedPeerNodeIds.v1"
    private let customBoxNamesKey = "coucou.customBoxNames.v1"
    private let onboardedKey = "coucou.hasCompletedOnboarding.v1"
    private let cachedPeersKey = "coucou.cachedPeers.v1"
    private let notifiedMsgIdsKey = "coucou.notifiedMsgIds.v1"

    private struct CachedPeerSnapshot: Codable {
        let id: UUID
        let nodeIdHex: String
        let irohAddrJson: String?
        let name: String
        let isBox: Bool
        let isAdmin: Bool
        let colorRaw: String
        let secondaryColorRaw: String?
    }

    public var totalUnreadCount: Int {
        conversations.reduce(0) { $0 + $1.unreadCount }
    }

    public var localNodeIdHex: String? {
        rustClient?.nodeIdHex()
    }

    public init() {
        #if DEBUG
        let qa = HelvetQALaunchConfig.current
        if qa.isSeeded {
            self.isQASeeded = true
            CoucouQAFixtures.applySeed(to: self)
            return
        }
        if qa.isEmpty {
            self.isQASeeded = true
            self.hasCompletedOnboarding = false
            return
        }
        #endif
        restorePersistedProfileIfAny()
    }

    private var dataDirectoryURL: URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let dir = base.appendingPathComponent("Coucou", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        CoucouKeychain.hardenDataDirectory(dir)
        return dir
    }

    private var dataDirectoryPath: String {
        dataDirectoryURL.path
    }

    private func loadPeerAddrMap() -> [String: String] {
        (defaults.dictionary(forKey: peerAddrsKey) as? [String: String]) ?? [:]
    }

    private func savePeerAddr(nodeIdHex: String, addrJson: String) {
        var map = loadPeerAddrMap()
        map[nodeIdHex] = addrJson
        defaults.set(map, forKey: peerAddrsKey)
    }

    private func removePeerAddr(nodeIdHex: String) {
        var map = loadPeerAddrMap()
        map.removeValue(forKey: nodeIdHex)
        defaults.set(map, forKey: peerAddrsKey)
    }

    private func loadDeletedPeerIds() -> Set<String> {
        Set(defaults.stringArray(forKey: deletedPeersKey) ?? [])
    }

    private func markPeerDeleted(_ nodeIdHex: String) {
        var set = loadDeletedPeerIds()
        set.insert(nodeIdHex)
        defaults.set(Array(set), forKey: deletedPeersKey)
    }

    private func unmarkPeerDeleted(_ nodeIdHex: String) {
        var set = loadDeletedPeerIds()
        set.remove(nodeIdHex)
        defaults.set(Array(set), forKey: deletedPeersKey)
    }

    private func loadCustomBoxNames() -> [String: String] {
        (defaults.dictionary(forKey: customBoxNamesKey) as? [String: String]) ?? [:]
    }

    private func saveCustomBoxName(nodeIdHex: String, name: String) {
        var map = loadCustomBoxNames()
        map[nodeIdHex] = name
        defaults.set(map, forKey: customBoxNamesKey)
    }

    /// Ordered FIFO history of notified message IDs so evicting beyond 250 never drops recent alerts.
    private func loadNotifiedMsgIdOrder() -> [String] {
        defaults.stringArray(forKey: notifiedMsgIdsKey) ?? []
    }

    private func saveNotifiedMsgIdOrder(_ orderedIds: [String]) {
        let bounded = Array(orderedIds.suffix(250))
        defaults.set(bounded, forKey: notifiedMsgIdsKey)
    }

    private func persistCachedPeers() {
        let snapshots = conversations.compactMap { c -> CachedPeerSnapshot? in
            guard let hex = c.peerNodeIdHex else { return nil }
            return CachedPeerSnapshot(
                id: c.id,
                nodeIdHex: hex,
                irohAddrJson: c.irohAddrJson,
                name: c.name,
                isBox: c.isBox,
                isAdmin: c.isAdmin,
                colorRaw: c.color.rawValue,
                secondaryColorRaw: c.secondaryColor?.rawValue
            )
        }
        if let data = try? JSONEncoder().encode(snapshots) {
            defaults.set(data, forKey: cachedPeersKey)
        }
        if !snapshots.isEmpty || hasCompletedOnboarding {
            defaults.set(true, forKey: onboardedKey)
        }
    }

    private func restoreCachedPeersImmediately() {
        guard let data = defaults.data(forKey: cachedPeersKey),
              let snapshots = try? JSONDecoder().decode([CachedPeerSnapshot].self, from: data),
              !snapshots.isEmpty else { return }
        let deleted = loadDeletedPeerIds()
        let customNames = loadCustomBoxNames()
        let addrMap = loadPeerAddrMap()
        let restored = snapshots.filter { !deleted.contains($0.nodeIdHex) }
        guard !restored.isEmpty else { return }

        conversations = restored.map { s in
            FamilyContactItem(
                id: s.id,
                peerNodeIdHex: s.nodeIdHex,
                irohAddrJson: addrMap[s.nodeIdHex] ?? s.irohAddrJson,
                name: customNames[s.nodeIdHex] ?? s.name,
                isBox: s.isBox,
                color: CoucouContactColor(rawValue: s.colorRaw) ?? .ciel,
                secondaryColor: s.secondaryColorRaw.flatMap { CoucouContactColor(rawValue: $0) },
                isOnline: true,
                hasNfcCard: true,
                cardUid: nil,
                hasSpokenName: true,
                isAdmin: s.isAdmin,
                simPort: nil,
                myPeerNodeIdHex: nil,
                messages: []
            )
        }
        managedBoxes = conversations.filter { $0.isBox && $0.isAdmin }.map { item in
            ManagedCoucouBox(
                id: item.id,
                name: item.name,
                wifiSsid: "Wi-Fi 2,4 GHz",
                isOnline: true,
                maxVolumePct: 75,
                quietStartHour: 20,
                quietStartMinute: 0,
                quietEndHour: 7,
                quietEndMinute: 30,
                isQuietActive: false,
                simPort: nil,
                myPeerNodeIdHex: item.peerNodeIdHex,
                contacts: []
            )
        }
        hasCompletedOnboarding = true
    }

    /// Restores a previously onboarded real iPhone Rust client from Application Support.
    /// Restores cached peers immediately so invited phones never flash or drop back to onboarding,
    /// and coalesces client creation through `ensureRustClient` so cold `BGAppRefreshTask` wakes
    /// never race with startup initialization.
    private func restorePersistedProfileIfAny() {
        guard let savedName = defaults.string(forKey: userNameKey), !savedName.isEmpty else { return }
        userFirstName = savedName
        restoreCachedPeersImmediately()
        if defaults.bool(forKey: onboardedKey) {
            hasCompletedOnboarding = true
        }
        Task { [savedName] in
            guard let client = try? await ensureRustClient(displayName: savedName) else { return }
            let peers = (try? await Task.detached { try client.listPeers() }.value) ?? []
            if !peers.isEmpty {
                hasCompletedOnboarding = true
                defaults.set(true, forKey: onboardedKey)
                // Only seed already-local messages silently if no sync has pulled yet.
                if !isSyncing {
                    _ = rebuildConversationsFromRust(client: client, peers: peers, notifyNew: false)
                }
            }
        }
    }

    public func prepareClient(displayName: String) async throws -> CoucouCompanionClient {
        try await ensureRustClient(displayName: displayName)
    }

    /// Registers a real Raspberry Pi 3B box enrolled over encrypted CoreBluetooth BLE GATT.
    public func registerBleEnrolledBox(
        ownerName: String,
        enrolled: FfiBleEnrolledBox,
        wifiSsid: String
    ) async -> UUID {
        userFirstName = ownerName
        defaults.set(ownerName, forKey: userNameKey)
        unmarkPeerDeleted(enrolled.peer.nodeIdHex)
        if !enrolled.boxIrohAddrJson.isEmpty {
            savePeerAddr(nodeIdHex: enrolled.peer.nodeIdHex, addrJson: enrolled.boxIrohAddrJson)
        }

        if let client = rustClient {
            let peers = (try? await Task.detached { try client.listPeers() }.value) ?? []
            rebuildConversationsFromRust(client: client, peers: peers, notifyNew: false)
        }

        let convID = conversations.first(where: { $0.peerNodeIdHex == enrolled.peer.nodeIdHex })?.id ?? UUID()
        if let idx = managedBoxes.firstIndex(where: { $0.id == convID || $0.myPeerNodeIdHex == enrolled.peer.nodeIdHex }) {
            managedBoxes[idx].name = enrolled.peer.displayName
            managedBoxes[idx].wifiSsid = wifiSsid
            managedBoxes[idx].isOnline = true
        } else {
            managedBoxes.append(
                ManagedCoucouBox(
                    id: convID,
                    name: enrolled.peer.displayName,
                    wifiSsid: wifiSsid,
                    isOnline: true,
                    maxVolumePct: 75,
                    quietStartHour: 20,
                    quietStartMinute: 0,
                    quietEndHour: 7,
                    quietEndMinute: 30,
                    isQuietActive: false,
                    simPort: nil,
                    myPeerNodeIdHex: enrolled.peer.nodeIdHex,
                    contacts: []
                )
            )
        }
        hasCompletedOnboarding = true
        defaults.set(true, forKey: onboardedKey)
        persistCachedPeers()
        CoucouNotificationManager.shared.requestAuthorizationIfNeeded()
        CoucouNotificationManager.shared.scheduleBackgroundRefresh()
        await refreshRealBoxState(boxID: convID)
        return convID
    }

    private func boxIrohAddr(for boxID: UUID) -> String? {
        guard let box = managedBoxes.first(where: { $0.id == boxID }) else { return nil }
        let map = loadPeerAddrMap()
        if let peerHex = box.myPeerNodeIdHex, let addr = map[peerHex], !addr.isEmpty {
            return addr
        }
        if let conv = conversations.first(where: { $0.id == boxID }),
           let addr = conv.irohAddrJson, !addr.isEmpty {
            return addr
        }
        return nil
    }

    /// Fetches live settings, contacts, and NFC card assignments from a real Pi 3B over `iroh`.
    public func refreshRealBoxState(boxID: UUID) async {
        guard let client = rustClient,
              let addrJson = boxIrohAddr(for: boxID),
              let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }) else {
            return
        }
        do {
            let state = try await Task.detached {
                try client.adminGetBoxState(boxIrohAddrJson: addrJson)
            }.value
            managedBoxes[bIdx].name = state.boxName
            managedBoxes[bIdx].firmwareVersion = state.firmwareVersion.isEmpty ? "0.1.0" : state.firmwareVersion
            managedBoxes[bIdx].micStatus = state.micStatus.isEmpty ? nil : state.micStatus
            managedBoxes[bIdx].maxVolumePct = Double(state.maxVolumePct)
            managedBoxes[bIdx].quietStartHour = Int(state.quietStartMin) / 60
            managedBoxes[bIdx].quietStartMinute = Int(state.quietStartMin) % 60
            managedBoxes[bIdx].quietEndHour = Int(state.quietEndMin) / 60
            managedBoxes[bIdx].quietEndMinute = Int(state.quietEndMin) % 60
            managedBoxes[bIdx].waitForReplyBeforeNext = state.waitForReplyBeforeNext
            managedBoxes[bIdx].isOnline = true
            managedBoxes[bIdx].contacts = state.contacts.map { c in
                let existing = managedBoxes[bIdx].contacts.first(where: { $0.peerNodeIdHex == c.nodeIdHex })
                return FamilyContactItem(
                    id: existing?.id ?? UUID(),
                    peerNodeIdHex: c.nodeIdHex,
                    irohAddrJson: nil,
                    name: c.displayName,
                    isBox: c.deviceKind == .box,
                    color: Self.swiftColor(from: c.color),
                    secondaryColor: c.secondaryColor.map { Self.swiftColor(from: $0) },
                    isOnline: true,
                    hasNfcCard: c.cardUid != nil,
                    cardUid: c.cardUid,
                    hasSpokenName: c.hasSpokenName,
                    isAdmin: c.role == .admin,
                    simPort: nil,
                    myPeerNodeIdHex: managedBoxes[bIdx].myPeerNodeIdHex,
                    messages: existing?.messages ?? []
                )
            }
            if let peerHex = managedBoxes[bIdx].myPeerNodeIdHex {
                saveCustomBoxName(nodeIdHex: peerHex, name: state.boxName)
            }
            if let cIdx = conversations.firstIndex(where: { $0.id == boxID }) {
                conversations[cIdx].name = state.boxName
                conversations[cIdx].isOnline = true
            }
            // Best-effort sync of the iPhone's IANA timezone (e.g. "Europe/Zurich") so quiet hours
            // follow exact local wall-clock time & DST even on read-only OverlayFS images.
            let tzName = TimeZone.current.identifier
            _ = try? await Task.detached {
                try client.adminSetTimezone(boxIrohAddrJson: addrJson, tzName: tzName)
            }.value
            persistCachedPeers()
            lastSyncError = nil
        } catch {
            managedBoxes[bIdx].isOnline = false
            if let cIdx = conversations.firstIndex(where: { $0.id == boxID }) {
                conversations[cIdx].isOnline = false
            }
            lastSyncError = "Impossible de joindre la boîte : \(error.coucouFriendlyMessage)"
        }
    }

    /// Renames a managed Coucou box live on the Raspberry Pi 3B via `iroh` (`SetSettings`)
    /// and updates both `Mes boîtes` and `Messages` immediately.
    @discardableResult
    public func renameBox(boxID: UUID, newName: String) async -> Bool {
        let trimmed = newName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }) else {
            return false
        }
        managedBoxes[bIdx].name = trimmed
        if let peerHex = managedBoxes[bIdx].myPeerNodeIdHex {
            saveCustomBoxName(nodeIdHex: peerHex, name: trimmed)
        }
        if let cIdx = conversations.firstIndex(where: { $0.id == boxID }) {
            conversations[cIdx].name = trimmed
        }
        persistCachedPeers()
        if managedBoxes[bIdx].simPort != nil {
            return true
        }
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else {
            return false
        }
        let box = managedBoxes[bIdx]
        let vol = UInt8(clamping: Int(box.maxVolumePct))
        let qStart = UInt16(box.quietStartHour * 60 + box.quietStartMinute)
        let qEnd = UInt16(box.quietEndHour * 60 + box.quietEndMinute)
        let waitForReply = box.waitForReplyBeforeNext
        do {
            try await Task.detached {
                try client.adminSetSettings(
                    boxIrohAddrJson: addrJson,
                    boxName: trimmed,
                    maxVolumePct: vol,
                    quietStartMin: qStart,
                    quietEndMin: qEnd,
                    waitForReplyBeforeNext: waitForReply
                )
            }.value
            managedBoxes[bIdx].isOnline = true
            return true
        } catch {
            managedBoxes[bIdx].isOnline = false
            lastSyncError = "Nom enregistré sur cet iPhone (sera appliqué dès que la boîte sera en ligne)."
            return false
        }
    }

    public func saveRealBoxSettings(boxID: UUID) async {
        guard let client = rustClient,
              let addrJson = boxIrohAddr(for: boxID),
              let box = managedBoxes.first(where: { $0.id == boxID }) else {
            return
        }
        let name = box.name
        let vol = UInt8(clamping: Int(box.maxVolumePct))
        let qStart = UInt16(box.quietStartHour * 60 + box.quietStartMinute)
        let qEnd = UInt16(box.quietEndHour * 60 + box.quietEndMinute)
        let waitForReply = box.waitForReplyBeforeNext
        let tzName = TimeZone.current.identifier
        _ = try? await Task.detached {
            try client.adminSetSettings(
                boxIrohAddrJson: addrJson,
                boxName: name,
                maxVolumePct: vol,
                quietStartMin: qStart,
                quietEndMin: qEnd,
                waitForReplyBeforeNext: waitForReply
            )
            try? client.adminSetTimezone(boxIrohAddrJson: addrJson, tzName: tzName)
        }.value
    }

    public func previewRealBoxLed(
        boxID: UUID,
        color: CoucouContactColor,
        secondaryColor: CoucouContactColor? = nil
    ) async {
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else { return }
        let ffiColor = Self.ffiColor(from: color)
        let ffiSec = (secondaryColor == color ? nil : secondaryColor).map { Self.ffiColor(from: $0) }
        _ = try? await Task.detached {
            try client.adminPreviewLed(boxIrohAddrJson: addrJson, color: ffiColor, secondaryColor: ffiSec)
        }.value
    }

    public func updateRealContact(
        boxID: UUID,
        peerNodeIdHex: String,
        displayName: String,
        color: CoucouContactColor,
        secondaryColor: CoucouContactColor? = nil,
        spokenPcm: [Int16] = []
    ) async throws {
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else {
            throw NSError(domain: "Coucou", code: 2, userInfo: [NSLocalizedDescriptionKey: "Boîte non connectée via iroh."])
        }
        let trimmedName = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        let finalName = trimmedName.isEmpty ? "Contact" : trimmedName
        let ffiColor = Self.ffiColor(from: color)
        let ffiSec = (secondaryColor == color ? nil : secondaryColor).map { Self.ffiColor(from: $0) }
        try await Task.detached {
            try client.adminUpdateContact(
                boxIrohAddrJson: addrJson,
                peerNodeIdHex: peerNodeIdHex,
                displayName: finalName,
                color: ffiColor,
                secondaryColor: ffiSec,
                spokenPcmI16: spokenPcm
            )
        }.value

        if let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }),
           let cIdx = managedBoxes[bIdx].contacts.firstIndex(where: { $0.peerNodeIdHex == peerNodeIdHex }) {
            managedBoxes[bIdx].contacts[cIdx].name = finalName
            managedBoxes[bIdx].contacts[cIdx].color = color
            managedBoxes[bIdx].contacts[cIdx].secondaryColor = (secondaryColor == color ? nil : secondaryColor)
            if !spokenPcm.isEmpty {
                managedBoxes[bIdx].contacts[cIdx].hasSpokenName = true
            }
        }
    }

    public func startRealNfcPairingOnly(
        boxID: UUID,
        peerNodeIdHex: String
    ) async throws {
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else {
            throw NSError(domain: "Coucou", code: 2, userInfo: [NSLocalizedDescriptionKey: "Boîte non connectée via iroh."])
        }
        try await Task.detached {
            try client.adminStartNfcPairing(
                boxIrohAddrJson: addrJson,
                peerNodeIdHex: peerNodeIdHex
            )
        }.value
    }

    public func updateContactAndStartRealNfcPairing(
        boxID: UUID,
        peerNodeIdHex: String,
        displayName: String,
        color: CoucouContactColor,
        secondaryColor: CoucouContactColor? = nil,
        spokenPcm: [Int16]
    ) async throws {
        try await updateRealContact(
            boxID: boxID,
            peerNodeIdHex: peerNodeIdHex,
            displayName: displayName,
            color: color,
            secondaryColor: secondaryColor,
            spokenPcm: spokenPcm
        )
        try await startRealNfcPairingOnly(boxID: boxID, peerNodeIdHex: peerNodeIdHex)
    }

    public func removeRealNfcCard(
        boxID: UUID,
        peerNodeIdHex: String
    ) async throws {
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else {
            throw NSError(domain: "Coucou", code: 2, userInfo: [NSLocalizedDescriptionKey: "Boîte non connectée via iroh."])
        }
        do {
            try await Task.detached {
                try client.adminRemoveNfcCard(
                    boxIrohAddrJson: addrJson,
                    peerNodeIdHex: peerNodeIdHex
                )
            }.value
        } catch {
            let msg = error.coucouFriendlyMessage.lowercased()
            if msg.contains("decode") || msg.contains("protocol") || msg.contains("variant") {
                throw NSError(
                    domain: "Coucou",
                    code: 306,
                    userInfo: [NSLocalizedDescriptionKey: "Mettez à jour la boîte en v0.3.6 pour dissocier une carte NFC sans supprimer le contact."]
                )
            }
            throw error
        }
        if let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }),
           let cIdx = managedBoxes[bIdx].contacts.firstIndex(where: { $0.peerNodeIdHex == peerNodeIdHex }) {
            managedBoxes[bIdx].contacts[cIdx].hasNfcCard = false
            managedBoxes[bIdx].contacts[cIdx].cardUid = nil
        }
    }

    public func fetchRealSpokenLabelPcm(
        boxID: UUID,
        peerNodeIdHex: String
    ) async throws -> [Int16] {
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else {
            throw NSError(domain: "Coucou", code: 2, userInfo: [NSLocalizedDescriptionKey: "Boîte non connectée via iroh."])
        }
        do {
            return try await Task.detached {
                try client.adminGetSpokenLabelPcm(
                    boxIrohAddrJson: addrJson,
                    peerNodeIdHex: peerNodeIdHex
                )
            }.value
        } catch {
            let msg = error.coucouFriendlyMessage.lowercased()
            if msg.contains("decode") || msg.contains("protocol") || msg.contains("variant") {
                throw NSError(
                    domain: "Coucou",
                    code: 306,
                    userInfo: [NSLocalizedDescriptionKey: "Mettez à jour la boîte en v0.3.6 pour réécouter le prénom vocal enregistré sur la boîte."]
                )
            }
            throw error
        }
    }

    public func revokeRealPeer(
        boxID: UUID,
        peerNodeIdHex: String
    ) async throws {
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else {
            throw NSError(domain: "Coucou", code: 2, userInfo: [NSLocalizedDescriptionKey: "Boîte non connectée via iroh."])
        }
        try await Task.detached {
            try client.adminRevokePeer(
                boxIrohAddrJson: addrJson,
                peerNodeIdHex: peerNodeIdHex
            )
        }.value
        if let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }) {
            managedBoxes[bIdx].contacts.removeAll { $0.peerNodeIdHex == peerNodeIdHex }
        }
        await refreshRealBoxState(boxID: boxID)
    }

    public func cancelRealNfcPairing(boxID: UUID) async {
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else { return }
        _ = try? await Task.detached {
            try client.adminCancelNfcPairing(boxIrohAddrJson: addrJson)
        }.value
    }

    public func createRealInvite(boxID: UUID, isAdmin: Bool) async throws -> String {
        let boxName = managedBoxes.first(where: { $0.id == boxID })?.name ?? "La boîte Coucou"
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else {
            throw NSError(
                domain: "Coucou",
                code: 3,
                userInfo: [NSLocalizedDescriptionKey: "\(boxName) est actuellement éteinte ou hors ligne."]
            )
        }
        let role: FfiPeerRole = isAdmin ? .admin : .contact
        do {
            let uri = try await withThrowingTaskGroup(of: String.self) { group in
                group.addTask {
                    try await Task.detached {
                        try client.adminCreateInvite(boxIrohAddrJson: addrJson, role: role)
                    }.value
                }
                group.addTask {
                    try await Task.sleep(for: .seconds(8))
                    throw NSError(
                        domain: "Coucou",
                        code: 408,
                        userInfo: [NSLocalizedDescriptionKey: "\(boxName) ne répond pas. Vérifiez qu’elle est branchée sur secteur et connectée au Wi-Fi."]
                    )
                }
                guard let first = try await group.next() else {
                    throw NSError(domain: "Coucou", code: 408, userInfo: [NSLocalizedDescriptionKey: "\(boxName) ne répond pas."])
                }
                group.cancelAll()
                return first
            }
            if let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }) {
                managedBoxes[bIdx].isOnline = true
            }
            return uri
        } catch {
            if let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }) {
                managedBoxes[bIdx].isOnline = false
            }
            if let cIdx = conversations.firstIndex(where: { $0.id == boxID }) {
                conversations[cIdx].isOnline = false
            }
            throw NSError(
                domain: "Coucou",
                code: 408,
                userInfo: [NSLocalizedDescriptionKey: "\(boxName) est actuellement éteinte ou hors ligne. Branchez-la sur secteur puis réessayez."]
            )
        }
    }

    /// Instructs a managed Coucou box to pair directly with another Coucou box using its invite QR/URI,
    /// so the remote box appears in the contacts list and can be bound to an NFC photo card!
    public func connectRemoteBox(
        boxID: UUID,
        rawInviteURI: String,
        color: CoucouContactColor = .lagon
    ) async throws -> String {
        let trimmed = rawInviteURI.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let parsed = Self.extractAddrJson(fromInviteURI: trimmed) else {
            throw NSError(
                domain: "Coucou",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Lien d’invitation incomplet. Scannez le QR code d’invitation généré par l’autre boîte Coucou."]
            )
        }
        let localBoxName = managedBoxes.first(where: { $0.id == boxID })?.name ?? "Votre boîte"
        guard let client = rustClient, let boxAddrJson = boxIrohAddr(for: boxID) else {
            throw NSError(
                domain: "Coucou",
                code: 3,
                userInfo: [NSLocalizedDescriptionKey: "\(localBoxName) est hors ligne. Branchez-la sur secteur puis réessayez."]
            )
        }
        let ffiColor = Self.ffiColor(from: color)
        let peer = try await withThrowingTaskGroup(of: FfiPeerSummary.self) { group in
            group.addTask {
                try await Task.detached {
                    try client.adminAcceptInvite(
                        boxIrohAddrJson: boxAddrJson,
                        inviterIrohAddrJson: parsed.addrJson,
                        inviteUri: trimmed,
                        color: ffiColor
                    )
                }.value
            }
            group.addTask {
                try await Task.sleep(for: .seconds(12))
                throw NSError(
                    domain: "Coucou",
                    code: 408,
                    userInfo: [NSLocalizedDescriptionKey: "Impossible de connecter les deux boîtes. Vérifiez qu’elles sont toutes les deux branchées et connectées au Wi-Fi."]
                )
            }
            guard let first = try await group.next() else {
                throw NSError(domain: "Coucou", code: 408, userInfo: [NSLocalizedDescriptionKey: "Délai dépassé."])
            }
            group.cancelAll()
            return first
        }
        await refreshRealBoxState(boxID: boxID)
        return peer.displayName
    }

    /// Lightweight GitHub Releases check (reads ~350-byte `manifest.json`) so the iPhone can
    /// immediately show whether a newer signed OTA firmware is available for a box.
    public func fetchLatestAvailableBoxVersion() async -> String? {
        guard let url = URL(string: "https://github.com/jminguely/Coucou/releases/latest/download/manifest.json") else {
            return nil
        }
        var req = URLRequest(url: url)
        req.timeoutInterval = 8
        req.cachePolicy = .reloadIgnoringLocalCacheData
        guard let (data, resp) = try? await URLSession.shared.data(for: req),
              let http = resp as? HTTPURLResponse,
              (200...299).contains(http.statusCode),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let version = obj["version"] as? String,
              !version.isEmpty else {
            return nil
        }
        return version
    }

    /// Compares two semantic version strings (e.g. `"0.3.0"` > `"0.2.0"`).
    public static func isVersion(_ candidate: String, newerThan current: String) -> Bool {
        let a = candidate.trimmingCharacters(in: CharacterSet(charactersIn: "vV ")).split(separator: ".").compactMap { Int($0) }
        let b = current.trimmingCharacters(in: CharacterSet(charactersIn: "vV ")).split(separator: ".").compactMap { Int($0) }
        let count = max(a.count, b.count)
        for i in 0..<count {
            let va = i < a.count ? a[i] : 0
            let vb = i < b.count ? b[i] : 0
            if va != vb { return va > vb }
        }
        return false
    }

    /// Triggers an immediate Ed25519-verified OTA check & install on the Raspberry Pi 3B over `iroh`
    /// (bypassing the background 6 h / 5 min idle timers).
    public func triggerBoxOtaUpdate(boxID: UUID) async throws -> FfiOtaUpdateResult {
        let boxName = managedBoxes.first(where: { $0.id == boxID })?.name ?? "La boîte Coucou"
        guard let client = rustClient, let addrJson = boxIrohAddr(for: boxID) else {
            throw NSError(
                domain: "Coucou",
                code: 3,
                userInfo: [NSLocalizedDescriptionKey: "\(boxName) est actuellement hors ligne. Branchez-la sur secteur et connectez-la au Wi-Fi pour la mettre à jour."]
            )
        }
        return try await withThrowingTaskGroup(of: FfiOtaUpdateResult.self) { group in
            group.addTask {
                try await Task.detached {
                    try client.adminTriggerOtaUpdate(boxIrohAddrJson: addrJson)
                }.value
            }
            group.addTask {
                try await Task.sleep(for: .seconds(90))
                throw NSError(
                    domain: "Coucou",
                    code: 408,
                    userInfo: [NSLocalizedDescriptionKey: "La mise à jour prend plus de temps que prévu. Laissez \(boxName) branchée quelques instants puis actualisez."]
                )
            }
            guard let first = try await group.next() else {
                throw NSError(domain: "Coucou", code: 408, userInfo: [NSLocalizedDescriptionKey: "Délai dépassé."])
            }
            group.cancelAll()
            return first
        }
    }

    /// Completely wipes local iPhone app data (SQLite, keys, sent audio, defaults) for a clean zero-terminal test run.
    public func resetAllLocalData() {
        clientInitTask?.cancel()
        clientInitTask = nil
        rustClient = nil
        conversations = []
        managedBoxes = []
        userFirstName = ""
        lastSyncError = nil
        hasCompletedOnboarding = false
        defaults.removeObject(forKey: peerAddrsKey)
        defaults.removeObject(forKey: userNameKey)
        defaults.removeObject(forKey: deletedPeersKey)
        defaults.removeObject(forKey: customBoxNamesKey)
        defaults.removeObject(forKey: onboardedKey)
        defaults.removeObject(forKey: cachedPeersKey)
        defaults.removeObject(forKey: notifiedMsgIdsKey)
        locallyPlayedIds.removeAll()
        CoucouNotificationManager.shared.updateBadge(unreadTotal: 0)
        CoucouKeychain.clearSecret()
        let dir = dataDirectoryURL
        try? FileManager.default.removeItem(at: dir)
    }

    private func ensureRustClient(displayName: String) async throws -> CoucouCompanionClient {
        if let existing = rustClient {
            return existing
        }
        if let inFlight = clientInitTask {
            let client = try await inFlight.value
            rustClient = client
            return client
        }
        let dirURL = dataDirectoryURL
        let dir = dirURL.path
        let hwSecret = CoucouKeychain.resolveHardwareSecret(dataDirectoryURL: dirURL)
        let task = Task.detached(priority: .userInitiated) { () throws -> CoucouCompanionClient in
            var lastError: Error?
            for attempt in 0..<3 {
                do {
                    return try CoucouCompanionClient.newWithSecret(
                        dataDir: dir,
                        displayName: displayName,
                        hardwareSecret: hwSecret,
                        localOnly: false
                    )
                } catch {
                    lastError = error
                    if attempt < 2 {
                        try? await Task.sleep(for: .milliseconds(700))
                    }
                }
            }
            throw lastError ?? NSError(
                domain: "Coucou",
                code: -1,
                userInfo: [NSLocalizedDescriptionKey: "Impossible d’initialiser le client Coucou."]
            )
        }
        clientInitTask = task
        do {
            let client = try await task.value
            rustClient = client
            clientInitTask = nil
            defaults.set(displayName, forKey: userNameKey)
            return client
        } catch {
            clientInitTask = nil
            throw error
        }
    }

    /// Parses `coucou://invite/v1?p=...&addr=<url_safe_b64>` and completes a REAL `iroh` QUIC
    /// cryptographic invite handshake directly with the Raspberry Pi 3B!
    public func acceptRealInviteURI(relativeName: String, rawInviteURI: String) async throws {
        lastSyncError = nil
        let trimmed = rawInviteURI.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let parsedAddr = Self.extractAddrJson(fromInviteURI: trimmed) else {
            throw NSError(
                domain: "Coucou",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Lien d’invitation incomplet (adresse réseau &addr= manquante). Générez-le avec la commande `invite` sur le Raspberry Pi."]
            )
        }

        userFirstName = relativeName
        let client = try await ensureRustClient(displayName: relativeName)

        let assignedRole = try await Task.detached {
            try client.acceptInviteUri(
                inviterIrohAddrJson: parsedAddr.addrJson,
                inviteUri: trimmed,
                color: .prairie
            )
        }.value

        savePeerAddr(nodeIdHex: parsedAddr.nodeIdHex, addrJson: parsedAddr.addrJson)
        unmarkPeerDeleted(parsedAddr.nodeIdHex)
        let peers = try await Task.detached { try client.listPeers() }.value
        rebuildConversationsFromRust(client: client, peers: peers, notifyNew: false)

        if assignedRole == .admin {
            if let boxPeer = peers.first(where: { $0.nodeIdHex == parsedAddr.nodeIdHex }),
               !managedBoxes.contains(where: { $0.myPeerNodeIdHex == boxPeer.nodeIdHex || $0.name == boxPeer.displayName }) {
                managedBoxes.append(
                    ManagedCoucouBox(
                        id: conversations.first(where: { $0.peerNodeIdHex == boxPeer.nodeIdHex })?.id ?? UUID(),
                        name: boxPeer.displayName,
                        wifiSsid: "Wi-Fi 2,4 GHz",
                        isOnline: true,
                        maxVolumePct: 75,
                        quietStartHour: 20,
                        quietStartMinute: 0,
                        quietEndHour: 7,
                        quietEndMinute: 30,
                        isQuietActive: false,
                        simPort: nil,
                        myPeerNodeIdHex: boxPeer.nodeIdHex,
                        contacts: []
                    )
                )
            }
        }
        hasCompletedOnboarding = true
        defaults.set(true, forKey: onboardedKey)
        persistCachedPeers()
        CoucouNotificationManager.shared.requestAuthorizationIfNeeded()
        CoucouNotificationManager.shared.scheduleBackgroundRefresh()
    }

    @discardableResult
    private func rebuildConversationsFromRust(
        client: CoucouCompanionClient,
        peers: [FfiPeerSummary],
        notifyNew: Bool = true,
        deferNotificationDelivery: Bool = false,
        peerOnlineOverrides: [String: Bool] = [:]
    ) -> [(senderName: String, durationSeconds: Int, msgId: UUID)] {
        let addrMap = loadPeerAddrMap()
        let deleted = loadDeletedPeerIds()
        let customNames = loadCustomBoxNames()
        var notifiedOrder = loadNotifiedMsgIdOrder()
        var notifiedSet = Set(notifiedOrder)
        var newlyArrivedForAlert: [(senderName: String, durationSeconds: Int, msgId: UUID)] = []
        var updated: [FamilyContactItem] = []

        for peer in peers where !deleted.contains(peer.nodeIdHex) {
            let existing = conversations.first(where: { $0.peerNodeIdHex == peer.nodeIdHex })
            let displayName = customNames[peer.nodeIdHex] ?? existing?.name ?? peer.displayName
            let ffiMsgs = (try? client.listMessages(peerNodeIdHex: peer.nodeIdHex)) ?? []
            let msgs: [VoiceMessageItem] = ffiMsgs.map { m in
                let uid = UUID(uuidString: m.msgId) ?? UUID()
                // Lazy PCM loading: reuse any already-loaded samples in RAM instead of re-decrypting
                // every voice message from disk on the main thread every 5 seconds!
                let prevPcm = existing?.messages.first(where: { $0.id == uid })?.pcmSamples ?? []
                let wave: [CGFloat]
                if !m.waveformPeaks.isEmpty {
                    wave = m.waveformPeaks.map { max(0.18, CGFloat($0) / 255.0) }
                } else if !prevPcm.isEmpty {
                    wave = IOSVoiceAudioEngine.extractWaveform(from: prevPcm)
                } else {
                    wave = Self.sampleWaveform(seed: Int(m.durationMs))
                }
                let isLocallyPlayed = locallyPlayedIds.contains(uid)
                let state: MessageDeliveryState = switch m.state {
                case "Played": .played
                case "Received": isLocallyPlayed ? .played : .received
                default: .queued
                }
                let unread = m.isIncoming && m.playedAtUtc == nil && !isLocallyPlayed
                let durationSecs = max(1, Int(m.durationMs) / 1000)

                if m.isIncoming {
                    let key = uid.uuidString.lowercased()
                    if !notifiedSet.contains(key) {
                        notifiedSet.insert(key)
                        notifiedOrder.append(key)
                        if notifyNew && unread {
                            newlyArrivedForAlert.append((displayName, durationSecs, uid))
                        }
                    }
                }

                return VoiceMessageItem(
                    id: uid,
                    isIncoming: m.isIncoming,
                    durationSeconds: durationSecs,
                    createdAt: Date(timeIntervalSince1970: TimeInterval(m.createdAtUtc)),
                    waveform: wave,
                    pcmSamples: prevPcm,
                    deliveryState: state,
                    isUnread: unread
                )
            }

            let resolvedOnline = peerOnlineOverrides[peer.nodeIdHex] ?? existing?.isOnline ?? true
            updated.append(
                FamilyContactItem(
                    id: existing?.id ?? UUID(),
                    peerNodeIdHex: peer.nodeIdHex,
                    irohAddrJson: addrMap[peer.nodeIdHex] ?? existing?.irohAddrJson,
                    name: displayName,
                    isBox: peer.deviceKind == .box,
                    color: Self.swiftColor(from: peer.color),
                    secondaryColor: peer.secondaryColor.map { Self.swiftColor(from: $0) },
                    isOnline: resolvedOnline,
                    hasNfcCard: true,
                    cardUid: nil,
                    hasSpokenName: true,
                    isAdmin: peer.role == .admin,
                    simPort: nil,
                    myPeerNodeIdHex: client.nodeIdHex(),
                    messages: msgs
                )
            )
            if let bIdx = managedBoxes.firstIndex(where: { $0.myPeerNodeIdHex == peer.nodeIdHex }) {
                managedBoxes[bIdx].isOnline = resolvedOnline
            }
        }
        conversations = updated
        // Keep managedBoxes in sync on relaunch ONLY for paired boxes where this phone is Admin.
        for item in updated where item.isBox && item.isAdmin {
            if !managedBoxes.contains(where: { $0.id == item.id || $0.myPeerNodeIdHex == item.peerNodeIdHex }) {
                managedBoxes.append(
                    ManagedCoucouBox(
                        id: item.id,
                        name: item.name,
                        wifiSsid: "Wi-Fi 2,4 GHz",
                        isOnline: item.isOnline,
                        maxVolumePct: 75,
                        quietStartHour: 20,
                        quietStartMinute: 0,
                        quietEndHour: 7,
                        quietEndMinute: 30,
                        isQuietActive: false,
                        simPort: nil,
                        myPeerNodeIdHex: item.peerNodeIdHex,
                        contacts: []
                    )
                )
            }
        }
        persistCachedPeers()
        saveNotifiedMsgIdOrder(notifiedOrder)

        let unreadTotal = totalUnreadCount
        if !deferNotificationDelivery {
            CoucouNotificationManager.shared.updateBadge(unreadTotal: unreadTotal)
            for alert in newlyArrivedForAlert {
                CoucouNotificationManager.shared.notifyNewVoice(
                    from: alert.senderName,
                    durationSeconds: alert.durationSeconds,
                    msgId: alert.msgId,
                    unreadTotal: unreadTotal
                )
            }
        }
        return newlyArrivedForAlert
    }

    /// Removes a box (and its paired conversation) locally on the iPhone — ideal after testing or unpairing.
    public func removeBox(boxID: UUID) {
        if let box = managedBoxes.first(where: { $0.id == boxID }) {
            if let peerHex = box.myPeerNodeIdHex {
                markPeerDeleted(peerHex)
                removePeerAddr(nodeIdHex: peerHex)
                conversations.removeAll { $0.peerNodeIdHex == peerHex }
            }
            conversations.removeAll { $0.id == boxID }
        }
        managedBoxes.removeAll { $0.id == boxID }
        persistCachedPeers()
        CoucouNotificationManager.shared.updateBadge(unreadTotal: totalUnreadCount)
    }

    /// Removes a conversation (and its matching box entry if it was a managed box).
    public func removeConversation(contactID: UUID) {
        if let contact = conversations.first(where: { $0.id == contactID }) {
            if let peerHex = contact.peerNodeIdHex {
                markPeerDeleted(peerHex)
                removePeerAddr(nodeIdHex: peerHex)
                managedBoxes.removeAll { $0.myPeerNodeIdHex == peerHex }
            }
            managedBoxes.removeAll { $0.id == contactID }
        }
        conversations.removeAll { $0.id == contactID }
        persistCachedPeers()
        CoucouNotificationManager.shared.updateBadge(unreadTotal: totalUnreadCount)
    }

    /// Completes initial box setup (wired to live `CoucouSimulator.app` when `simPort` is provided).
    public func completeBoxSetup(
        ownerName: String,
        boxName: String,
        wifiSsid: String,
        sentFirstTestVoice: Bool,
        simPort: Int? = nil,
        myPeerNodeIdHex: String? = nil
    ) {
        userFirstName = ownerName
        let initialMessages: [VoiceMessageItem] = sentFirstTestVoice
            ? [
                VoiceMessageItem(
                    id: UUID(),
                    isIncoming: false,
                    durationSeconds: 3,
                    createdAt: Date(),
                    waveform: Self.sampleWaveform(seed: 1),
                    pcmSamples: [],
                    deliveryState: .received,
                    isUnread: false
                ),
            ]
            : []

        let boxID = UUID()
        let boxContact = FamilyContactItem(
            id: boxID,
            peerNodeIdHex: nil,
            irohAddrJson: nil,
            name: boxName,
            isBox: true,
            color: .ciel,
            isOnline: true,
            hasNfcCard: false,
            cardUid: nil,
            hasSpokenName: true,
            isAdmin: true,
            simPort: simPort,
            myPeerNodeIdHex: myPeerNodeIdHex,
            messages: initialMessages
        )

        let selfContact = FamilyContactItem(
            id: UUID(),
            peerNodeIdHex: myPeerNodeIdHex,
            irohAddrJson: nil,
            name: ownerName,
            isBox: false,
            color: .prairie,
            isOnline: true,
            hasNfcCard: false,
            cardUid: nil,
            hasSpokenName: false,
            isAdmin: true,
            simPort: simPort,
            myPeerNodeIdHex: myPeerNodeIdHex,
            messages: []
        )

        let box = ManagedCoucouBox(
            id: boxID,
            name: boxName,
            wifiSsid: wifiSsid,
            isOnline: true,
            maxVolumePct: 75,
            quietStartHour: 20,
            quietStartMinute: 0,
            quietEndHour: 7,
            quietEndMinute: 30,
            isQuietActive: false,
            simPort: simPort,
            myPeerNodeIdHex: myPeerNodeIdHex,
            contacts: [selfContact]
        )

        managedBoxes.append(box)
        conversations.insert(boxContact, at: 0)
        hasCompletedOnboarding = true

        #if DEBUG && targetEnvironment(simulator)
        if simPort != nil {
            Task { await syncAll() }
        }
        #endif
    }

    public func completeJoinAsRelative(relativeName: String, inviterBoxName: String) {
        userFirstName = relativeName
        managedBoxes = []
        conversations = [
            FamilyContactItem(
                id: UUID(),
                peerNodeIdHex: nil,
                irohAddrJson: nil,
                name: inviterBoxName,
                isBox: true,
                color: .prairie,
                isOnline: true,
                hasNfcCard: true,
                cardUid: nil,
                hasSpokenName: true,
                isAdmin: false,
                simPort: nil,
                myPeerNodeIdHex: nil,
                messages: []
            ),
        ]
        hasCompletedOnboarding = true
    }

    public func sendVoiceMessage(to contactID: UUID, durationSeconds: Int, pcmSamples: [Int16] = []) {
        guard let idx = conversations.firstIndex(where: { $0.id == contactID }) else { return }
        let contact = conversations[idx]
        let waveform = pcmSamples.isEmpty
            ? Self.sampleWaveform(seed: durationSeconds + contact.messages.count)
            : IOSVoiceAudioEngine.extractWaveform(from: pcmSamples)

        // 1. Real Rust `iroh` P2P delivery (physical iPhone <-> Raspberry Pi 3B!)
        if let client = rustClient, let peerHex = contact.peerNodeIdHex {
            guard !pcmSamples.isEmpty else {
                lastSyncError = "Enregistrement vide — vérifiez l’accès au micro."
                return
            }
            let pcmToSend = pcmSamples
            let durationMs = UInt32(max(1, durationSeconds) * 1000)
            let addrJson = contact.irohAddrJson
            let optimisticID = UUID()
            conversations[idx].messages.append(
                VoiceMessageItem(
                    id: optimisticID,
                    isIncoming: false,
                    durationSeconds: max(1, durationSeconds),
                    createdAt: Date(),
                    waveform: waveform,
                    pcmSamples: pcmToSend,
                    deliveryState: .queued,
                    isUnread: false
                )
            )
            Task {
                do {
                    let sentMsgId = try await Task.detached {
                        try client.sendVoicePcm(
                            peerIrohAddrJson: addrJson,
                            peerNodeIdHex: peerHex,
                            pcmI16: pcmToSend,
                            durationMs: durationMs
                        )
                    }.value
                    Self.saveSentAudio(msgId: sentMsgId, pcm: pcmToSend)
                    let peers = (try? await Task.detached { try client.listPeers() }.value) ?? []
                    self.lastSyncError = nil
                    self.rebuildConversationsFromRust(client: client, peers: peers)

                    // If the message stayed queued (e.g. right after first Wi-Fi setup while iroh settles),
                    // automatically flush outbox 2.5 s later so the very first message always delivers!
                    let stillQueued = self.conversations
                        .first(where: { $0.peerNodeIdHex == peerHex })?
                        .messages.last(where: { !$0.isIncoming })?.deliveryState == .queued
                    if stillQueued, let addr = addrJson {
                        try? await Task.sleep(for: .milliseconds(2500))
                        _ = try? await Task.detached {
                            try client.flushOutboxTo(boxIrohAddrJson: addr, peerNodeIdHex: peerHex)
                        }.value
                        let refreshedPeers = (try? await Task.detached { try client.listPeers() }.value) ?? []
                        self.rebuildConversationsFromRust(client: client, peers: refreshedPeers)
                    }
                } catch {
                    self.lastSyncError = "Envoi différé : \(error.coucouFriendlyMessage)"
                }
            }
            return
        }

        // 2. Simulator HTTP bridge fallback
        let msg = VoiceMessageItem(
            id: UUID(),
            isIncoming: false,
            durationSeconds: max(1, durationSeconds),
            createdAt: Date(),
            waveform: waveform,
            pcmSamples: pcmSamples,
            deliveryState: contact.isOnline ? .received : .queued,
            isUnread: false
        )
        conversations[idx].messages.append(msg)

        #if DEBUG && targetEnvironment(simulator)
        if let port = contact.simPort, let myPeer = contact.myPeerNodeIdHex {
            let pcmB64 = IOSVoiceAudioEngine.encodePCMBase64(pcmSamples)
            Task {
                try? await SimBoxBridgeClient.sendVoice(
                    port: port,
                    peerNodeIdHex: myPeer,
                    durationMs: max(1, durationSeconds) * 1000,
                    pcmI16Base64: pcmB64
                )
            }
        }
        #endif
    }

    /// Lazily loads decoded 24 kHz PCM for playback on demand (keeps foreground 5 s sync zero-overhead!).
    public func loadPcmForPlayback(message: VoiceMessageItem) -> [Int16] {
        if !message.pcmSamples.isEmpty {
            return message.pcmSamples
        }
        let idStr = message.id.uuidString.lowercased()
        if message.isIncoming, let client = rustClient {
            return (try? client.readMessagePcm(msgId: idStr)) ?? []
        }
        return Self.loadSentAudio(msgId: idStr)
    }

    public func markPlayed(contactID: UUID, messageID: UUID) {
        guard let cIdx = conversations.firstIndex(where: { $0.id == contactID }),
              let mIdx = conversations[cIdx].messages.firstIndex(where: { $0.id == messageID }) else {
            return
        }
        locallyPlayedIds.insert(messageID)
        conversations[cIdx].messages[mIdx].isUnread = false
        conversations[cIdx].messages[mIdx].deliveryState = .played
        CoucouNotificationManager.shared.updateBadge(unreadTotal: totalUnreadCount)

        if let client = rustClient {
            let idString = messageID.uuidString.lowercased()
            Task.detached {
                try? client.markMessagePlayed(msgId: idString)
            }
        }
    }

    /// Called by iOS `BGAppRefreshTask`: wakes the coalesced Rust `iroh` client, pulls new E2EE
    /// voices from all paired boxes within a strict 22 s safety budget (avoiding iOS's 30 s watchdog
    /// penalty), awaits `UNUserNotificationCenter` XPC delivery, and records local timing telemetry.
    public func performBackgroundSync() async {
        let startedAt = Date()
        guard let savedName = defaults.string(forKey: userNameKey), !savedName.isEmpty else {
            CoucouNotificationManager.shared.recordBackgroundRefresh(summary: "Ignoré (non configuré)")
            return
        }

        enum BgOutcome {
            case finished(newCount: Int, error: String?)
            case timedOut
        }

        let outcome: BgOutcome = await withTaskGroup(of: BgOutcome.self) { group in
            group.addTask { @MainActor in
                do {
                    _ = try await self.ensureRustClient(displayName: savedName)
                } catch {
                    return .finished(newCount: 0, error: "Client indisponible")
                }
                let newCount = await self.syncAll(awaitNotifications: true)
                return .finished(newCount: newCount, error: self.lastSyncError)
            }
            group.addTask {
                try? await Task.sleep(for: .seconds(22))
                return .timedOut
            }
            let first = await group.next() ?? .timedOut
            group.cancelAll()
            return first
        }

        let elapsed = String(format: "%.1f s", Date().timeIntervalSince(startedAt))
        switch outcome {
        case .timedOut:
            CoucouNotificationManager.shared.recordBackgroundRefresh(summary: "Timeout (\(elapsed))")
        case .finished(let newCount, let err):
            if newCount > 0 {
                let plural = newCount > 1 ? "nouveaux" : "nouveau"
                CoucouNotificationManager.shared.recordBackgroundRefresh(
                    summary: "OK • \(newCount) \(plural) (\(elapsed))"
                )
            } else if let err, !err.isEmpty {
                CoucouNotificationManager.shared.recordBackgroundRefresh(
                    summary: "Hors ligne (\(elapsed))"
                )
            } else {
                CoucouNotificationManager.shared.recordBackgroundRefresh(
                    summary: "OK • à jour (\(elapsed))"
                )
            }
        }
    }

    public func pairNfcCard(
        boxID: UUID,
        contactID: UUID,
        color: CoucouContactColor,
        secondaryColor: CoucouContactColor? = nil,
        cardUid: String? = nil
    ) {
        guard let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }),
              let cIdx = managedBoxes[bIdx].contacts.firstIndex(where: { $0.id == contactID }) else {
            return
        }
        managedBoxes[bIdx].contacts[cIdx].color = color
        managedBoxes[bIdx].contacts[cIdx].secondaryColor = (secondaryColor == color ? nil : secondaryColor)
        managedBoxes[bIdx].contacts[cIdx].hasSpokenName = true
        managedBoxes[bIdx].contacts[cIdx].hasNfcCard = true
        if let cardUid {
            managedBoxes[bIdx].contacts[cIdx].cardUid = cardUid
        }
    }

    /// Foreground auto-sync loop: keeps messages & delivery states live every 5 seconds while the app is open.
    public func runForegroundAutoSyncLoop() async {
        guard !isQASeeded else { return }
        while !Task.isCancelled {
            await syncAll()
            try? await Task.sleep(for: .seconds(5))
        }
    }

    /// Refreshes firmware version & live state for all managed boxes.
    public func refreshAllManagedBoxes() async {
        for box in managedBoxes where box.simPort == nil {
            await refreshRealBoxState(boxID: box.id)
        }
    }

    /// Synchronizes both real `iroh` peers (flushing queued outgoing voice + pulling incoming voice from Pi 3B)
    /// and Simulator boxes when running on macOS Simulator.
    /// Returns the number of newly arrived incoming voice messages detected during this sync.
    @discardableResult
    public func syncAll(awaitNotifications: Bool = false) async -> Int {
        guard !isQASeeded else { return 0 }
        guard !isSyncing else { return 0 }
        isSyncing = true
        defer { isSyncing = false }

        var newAlerts: [(senderName: String, durationSeconds: Int, msgId: UUID)] = []

        // 1. Real Rust `iroh` flush + pull for every paired box
        if let client = rustClient {
            let addrMap = loadPeerAddrMap()
            let deleted = loadDeletedPeerIds()
            let peers = (try? await Task.detached { try client.listPeers() }.value) ?? []
            var onlineStatusByPeer: [String: Bool] = [:]
            for peer in peers where !deleted.contains(peer.nodeIdHex) {
                if let addrJson = addrMap[peer.nodeIdHex] {
                    do {
                        _ = try? await Task.detached {
                            try client.flushOutboxTo(boxIrohAddrJson: addrJson, peerNodeIdHex: peer.nodeIdHex)
                        }.value
                        _ = try await Task.detached {
                            try client.pullFromBox(boxIrohAddrJson: addrJson)
                        }.value
                        onlineStatusByPeer[peer.nodeIdHex] = true
                        lastSyncError = nil
                    } catch {
                        onlineStatusByPeer[peer.nodeIdHex] = false
                        lastSyncError = "Boîte temporairement injoignable (\(peer.displayName))."
                    }
                }
            }
            newAlerts = rebuildConversationsFromRust(
                client: client,
                peers: peers,
                notifyNew: true,
                deferNotificationDelivery: awaitNotifications,
                peerOnlineOverrides: onlineStatusByPeer
            )
            if awaitNotifications {
                let unreadTotal = totalUnreadCount
                await CoucouNotificationManager.shared.updateBadgeAsync(unreadTotal: unreadTotal)
                for alert in newAlerts {
                    await CoucouNotificationManager.shared.notifyNewVoiceAsync(
                        from: alert.senderName,
                        durationSeconds: alert.durationSeconds,
                        msgId: alert.msgId,
                        unreadTotal: unreadTotal
                    )
                }
            }
        }

        // 2. Simulator HTTP bridge sync
        await syncSimulatedBoxes()
        return newAlerts.count
    }

    public func syncSimulatedBoxes() async {
        #if DEBUG && targetEnvironment(simulator)
        for bIdx in managedBoxes.indices {
            guard let port = managedBoxes[bIdx].simPort else { continue }
            if let status = try? await SimBoxBridgeClient.fetchStatus(port: port) {
                managedBoxes[bIdx].name = status.box_name
                managedBoxes[bIdx].isOnline = status.wifi_online
                if let ssid = status.wifi_ssid {
                    managedBoxes[bIdx].wifiSsid = ssid
                }
                managedBoxes[bIdx].contacts = status.peers.map { peer in
                    let existing = managedBoxes[bIdx].contacts.first { $0.peerNodeIdHex == peer.node_id_hex }
                    return FamilyContactItem(
                        id: existing?.id ?? UUID(),
                        peerNodeIdHex: peer.node_id_hex,
                        irohAddrJson: nil,
                        name: peer.display_name,
                        isBox: false,
                        color: CoucouContactColor(rawValue: peer.color) ?? .ciel,
                        isOnline: true,
                        hasNfcCard: peer.card_uid != nil,
                        cardUid: peer.card_uid,
                        hasSpokenName: peer.card_uid != nil || (existing?.hasSpokenName ?? false),
                        isAdmin: peer.role == "Admin",
                        simPort: port,
                        myPeerNodeIdHex: managedBoxes[bIdx].myPeerNodeIdHex,
                        messages: existing?.messages ?? []
                    )
                }

                if let cIdx = conversations.firstIndex(where: { $0.id == managedBoxes[bIdx].id }) {
                    conversations[cIdx].isOnline = status.wifi_online
                    conversations[cIdx].name = status.box_name
                    if let myPeer = managedBoxes[bIdx].myPeerNodeIdHex,
                       let pulled = try? await SimBoxBridgeClient.pullOutbox(port: port, peerNodeIdHex: myPeer) {
                        for item in pulled {
                            let msgId = UUID(uuidString: item.msg_id) ?? UUID()
                            if !conversations[cIdx].messages.contains(where: { $0.id == msgId }) {
                                let pcm = IOSVoiceAudioEngine.decodePCMBase64(item.pcm_i16_b64)
                                let wave = pcm.isEmpty
                                    ? Self.sampleWaveform(seed: item.duration_ms)
                                    : IOSVoiceAudioEngine.extractWaveform(from: pcm)
                                conversations[cIdx].messages.append(
                                    VoiceMessageItem(
                                        id: msgId,
                                        isIncoming: true,
                                        durationSeconds: max(1, item.duration_ms / 1000),
                                        createdAt: Date(timeIntervalSince1970: TimeInterval(item.created_at_utc)),
                                        waveform: wave,
                                        pcmSamples: pcm,
                                        deliveryState: .received,
                                        isUnread: true
                                    )
                                )
                            }
                        }
                    }
                }
            }
        }
        #endif
    }

    // MARK: - Helpers

    private static func extractAddrJson(fromInviteURI uri: String) -> (addrJson: String, nodeIdHex: String)? {
        guard let comps = URLComponents(string: uri),
              let addrB64 = comps.queryItems?.first(where: { $0.name == "addr" })?.value else {
            return nil
        }
        // URL-safe base64 without padding -> standard base64
        var std = addrB64.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        while std.count % 4 != 0 { std.append("=") }
        guard let data = Data(base64Encoded: std),
              let addrJson = String(data: data, encoding: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let nodeIdHex = obj["id"] as? String else {
            return nil
        }
        return (addrJson, nodeIdHex)
    }

    private static func swiftColor(from c: FfiContactColor) -> CoucouContactColor {
        switch c {
        case .coquelicot: .coquelicot
        case .mandarine: .mandarine
        case .tournesol: .tournesol
        case .prairie: .prairie
        case .lagon: .lagon
        case .ciel: .ciel
        case .framboise: .framboise
        case .neige: .neige
        }
    }

    private static func ffiColor(from c: CoucouContactColor) -> FfiContactColor {
        switch c {
        case .coquelicot: .coquelicot
        case .mandarine: .mandarine
        case .tournesol: .tournesol
        case .prairie: .prairie
        case .lagon: .lagon
        case .ciel: .ciel
        case .framboise: .framboise
        case .neige: .neige
        }
    }

    private static func sentAudioDirectory() -> URL {
        let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        var dir = appSupport.appendingPathComponent("Coucou/sent-audio", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? dir.setResourceValues(values)
        return dir
    }

    private static func saveSentAudio(msgId: String, pcm: [Int16]) {
        guard !pcm.isEmpty else { return }
        let fileURL = sentAudioDirectory().appendingPathComponent("\(msgId).pcm")
        var data = Data(capacity: pcm.count * 2)
        for sample in pcm {
            var le = sample.littleEndian
            withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
        }
        try? data.write(to: fileURL, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        Self.pruneOldSentAudioFiles(maxFiles: 40)
    }

    private static func pruneOldSentAudioFiles(maxFiles: Int) {
        let dir = sentAudioDirectory()
        guard let urls = try? FileManager.default.contentsOfDirectory(
            at: dir,
            includingPropertiesForKeys: [.contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ), urls.count > maxFiles else {
            return
        }
        let sorted = urls.sorted { a, b in
            let da = (try? a.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            let db = (try? b.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            return da > db
        }
        for stale in sorted.dropFirst(maxFiles) {
            try? FileManager.default.removeItem(at: stale)
        }
    }

    private static func loadSentAudio(msgId: String) -> [Int16] {
        let fileURL = sentAudioDirectory().appendingPathComponent("\(msgId).pcm")
        guard let data = try? Data(contentsOf: fileURL), data.count >= 2 else { return [] }
        let count = data.count / 2
        var out = [Int16]()
        out.reserveCapacity(count)
        data.withUnsafeBytes { raw in
            for i in 0..<count {
                let lo = UInt16(raw[i * 2])
                let hi = UInt16(raw[i * 2 + 1]) << 8
                out.append(Int16(bitPattern: lo | hi))
            }
        }
        return out
    }

    private static func fallbackTonePCM(seconds: Int) -> [Int16] {
        let count = max(1, min(seconds, 5)) * 24_000
        return (0..<count).map { i in
            let t = Double(i) / 24_000.0
            return Int16(sin(2.0 * .pi * 523.25 * t) * 10_000.0)
        }
    }

    public static func sampleWaveform(seed: Int) -> [CGFloat] {
        (0..<28).map { i in
            let v = abs(sin(Double(i + seed * 3) * 0.55) * cos(Double(i) * 0.23))
            return CGFloat(max(0.18, min(1.0, v)))
        }
    }
}
