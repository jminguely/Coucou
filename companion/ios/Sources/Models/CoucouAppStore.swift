import Foundation
import Observation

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
    public var name: String
    public var isBox: Bool
    public var color: CoucouContactColor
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
}

public struct ManagedCoucouBox: Identifiable, Sendable {
    public let id: UUID
    public var name: String
    public var wifiSsid: String
    public var isOnline: Bool
    public var maxVolumePct: Double
    public var quietStartHour: Int
    public var quietStartMinute: Int
    public var quietEndHour: Int
    public var quietEndMinute: Int
    public var isQuietActive: Bool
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

    public init() {}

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
            Task { await syncSimulatedBoxes() }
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
                messages: [
                    VoiceMessageItem(
                        id: UUID(),
                        isIncoming: true,
                        durationSeconds: 7,
                        createdAt: Date().addingTimeInterval(-180),
                        waveform: Self.sampleWaveform(seed: 3),
                        pcmSamples: [],
                        deliveryState: .received,
                        isUnread: true
                    ),
                ]
            ),
        ]
        hasCompletedOnboarding = true
    }

    public func sendVoiceMessage(to contactID: UUID, durationSeconds: Int, pcmSamples: [Int16] = []) {
        guard let idx = conversations.firstIndex(where: { $0.id == contactID }) else { return }
        let isOnline = conversations[idx].isOnline
        let waveform = pcmSamples.isEmpty
            ? Self.sampleWaveform(seed: durationSeconds + conversations[idx].messages.count)
            : IOSVoiceAudioEngine.extractWaveform(from: pcmSamples)
        let msg = VoiceMessageItem(
            id: UUID(),
            isIncoming: false,
            durationSeconds: max(1, durationSeconds),
            createdAt: Date(),
            waveform: waveform,
            pcmSamples: pcmSamples,
            deliveryState: isOnline ? .received : .queued,
            isUnread: false
        )
        conversations[idx].messages.append(msg)

        #if DEBUG && targetEnvironment(simulator)
        if let port = conversations[idx].simPort,
           let myPeer = conversations[idx].myPeerNodeIdHex {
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

    public func markPlayed(contactID: UUID, messageID: UUID) {
        guard let cIdx = conversations.firstIndex(where: { $0.id == contactID }),
              let mIdx = conversations[cIdx].messages.firstIndex(where: { $0.id == messageID }) else {
            return
        }
        conversations[cIdx].messages[mIdx].isUnread = false
        conversations[cIdx].messages[mIdx].deliveryState = .played
    }

    public func pairNfcCard(boxID: UUID, contactID: UUID, color: CoucouContactColor, cardUid: String? = nil) {
        guard let bIdx = managedBoxes.firstIndex(where: { $0.id == boxID }),
              let cIdx = managedBoxes[bIdx].contacts.firstIndex(where: { $0.id == contactID }) else {
            return
        }
        managedBoxes[bIdx].contacts[cIdx].color = color
        managedBoxes[bIdx].contacts[cIdx].hasSpokenName = true
        managedBoxes[bIdx].contacts[cIdx].hasNfcCard = true
        if let cardUid {
            managedBoxes[bIdx].contacts[cIdx].cardUid = cardUid
        }
    }

    /// Synchronizes live contacts, NFC card status, online state, and queued voice messages
    /// from `CoucouSimulator.app` when running in iOS Simulator.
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

    public static func sampleWaveform(seed: Int) -> [CGFloat] {
        (0..<28).map { i in
            let v = abs(sin(Double(i + seed * 3) * 0.55) * cos(Double(i) * 0.23))
            return CGFloat(max(0.18, min(1.0, v)))
        }
    }
}
