#if DEBUG
import Foundation
import SwiftUI

/// Universal Helvet `#if DEBUG` launch-argument configuration for Coucou Visual QA.
public struct HelvetQALaunchConfig: Sendable {
    public let isSeeded: Bool
    public let isEmpty: Bool
    public let forcedAppearance: String?

    public var isActive: Bool { isSeeded || isEmpty }

    public static let current: HelvetQALaunchConfig = {
        let args = ProcessInfo.processInfo.arguments
        let seeded = args.contains("--helvet-qa-seed")
        let empty = args.contains("--helvet-qa-empty")
        var appearance: String?
        if let idx = args.firstIndex(of: "--helvet-qa-appearance"), idx + 1 < args.count {
            let val = args[idx + 1].lowercased()
            if val == "light" || val == "dark" {
                appearance = val
            }
        }
        return HelvetQALaunchConfig(
            isSeeded: seeded,
            isEmpty: empty,
            forcedAppearance: appearance
        )
    }()

    public var preferredColorScheme: ColorScheme? {
        switch forcedAppearance {
        case "light": return .light
        case "dark": return .dark
        default: return nil
        }
    }
}

/// Deterministic stress-test family fixtures for Coucou Visual QA (zero network, Keychain, or hardware access).
public enum CoucouQAFixtures {
    private static let baseDate = Date(timeIntervalSince1970: 1_766_900_000)

    public static let familyBoxId = UUID(uuidString: "C00C0001-0000-4000-8000-000000000001")!
    public static let uncleBoxId = UUID(uuidString: "C00C0001-0000-4000-8000-000000000002")!
    public static let auntContactId = UUID(uuidString: "C00C0001-0000-4000-8000-000000000003")!

    @MainActor
    public static func applySeed(to store: CoucouAppStore) {
        let mamieMessages: [VoiceMessageItem] = [
            VoiceMessageItem(
                id: UUID(uuidString: "C00C0002-0000-4000-8000-000000000001")!,
                isIncoming: true,
                durationSeconds: 18,
                createdAt: baseDate.addingTimeInterval(-3600 * 14),
                waveform: CoucouAppStore.sampleWaveform(seed: 18),
                pcmSamples: [],
                deliveryState: .played,
                isUnread: false
            ),
            VoiceMessageItem(
                id: UUID(uuidString: "C00C0002-0000-4000-8000-000000000002")!,
                isIncoming: false,
                durationSeconds: 27,
                createdAt: baseDate.addingTimeInterval(-3600 * 5),
                waveform: CoucouAppStore.sampleWaveform(seed: 27),
                pcmSamples: [],
                deliveryState: .played,
                isUnread: false
            ),
            VoiceMessageItem(
                id: UUID(uuidString: "C00C0002-0000-4000-8000-000000000003")!,
                isIncoming: true,
                durationSeconds: 42,
                createdAt: baseDate.addingTimeInterval(-1200),
                waveform: CoucouAppStore.sampleWaveform(seed: 42),
                pcmSamples: [],
                deliveryState: .received,
                isUnread: true
            ),
            VoiceMessageItem(
                id: UUID(uuidString: "C00C0002-0000-4000-8000-000000000004")!,
                isIncoming: true,
                durationSeconds: 9,
                createdAt: baseDate.addingTimeInterval(-300),
                waveform: CoucouAppStore.sampleWaveform(seed: 9),
                pcmSamples: [],
                deliveryState: .received,
                isUnread: true
            )
        ]

        let uncleMessages: [VoiceMessageItem] = [
            VoiceMessageItem(
                id: UUID(uuidString: "C00C0002-0000-4000-8000-000000000010")!,
                isIncoming: false,
                durationSeconds: 15,
                createdAt: baseDate.addingTimeInterval(-7200),
                waveform: CoucouAppStore.sampleWaveform(seed: 15),
                pcmSamples: [],
                deliveryState: .received,
                isUnread: false
            )
        ]

        let contacts: [FamilyContactItem] = [
            FamilyContactItem(
                id: UUID(uuidString: "C00C0003-0000-4000-8000-000000000001")!,
                peerNodeIdHex: "qa-peer-mamie",
                irohAddrJson: nil,
                name: "Mamie & Papi",
                isBox: false,
                color: .coquelicot,
                secondaryColor: .tournesol,
                isOnline: true,
                hasNfcCard: true,
                cardUid: "04:A1:B2:C3",
                hasSpokenName: true,
                isAdmin: true,
                simPort: nil,
                myPeerNodeIdHex: nil,
                messages: []
            ),
            FamilyContactItem(
                id: auntContactId,
                peerNodeIdHex: "qa-peer-anna",
                irohAddrJson: nil,
                name: "Tante Anna-Sophia",
                isBox: false,
                color: .lagon,
                secondaryColor: nil,
                isOnline: true,
                hasNfcCard: false,
                cardUid: nil,
                hasSpokenName: true,
                isAdmin: false,
                simPort: nil,
                myPeerNodeIdHex: nil,
                messages: []
            )
        ]

        let box1 = FamilyContactItem(
            id: familyBoxId,
            peerNodeIdHex: "qa-box-1",
            irohAddrJson: nil,
            name: "Chambre de Camille & Léo",
            isBox: true,
            color: .prairie,
            secondaryColor: .ciel,
            isOnline: true,
            hasNfcCard: true,
            cardUid: nil,
            hasSpokenName: true,
            isAdmin: true,
            simPort: nil,
            myPeerNodeIdHex: nil,
            messages: mamieMessages
        )

        let box2 = FamilyContactItem(
            id: uncleBoxId,
            peerNodeIdHex: "qa-box-2",
            irohAddrJson: nil,
            name: "Maison de Genève (Grand-mère)",
            isBox: true,
            color: .mandarine,
            secondaryColor: nil,
            isOnline: false,
            hasNfcCard: true,
            cardUid: nil,
            hasSpokenName: true,
            isAdmin: false,
            simPort: nil,
            myPeerNodeIdHex: nil,
            messages: uncleMessages
        )

        store.userFirstName = "Julien"
        store.hasCompletedOnboarding = true
        store.conversations = [box1, box2]
        store.managedBoxes = [
            ManagedCoucouBox(
                id: familyBoxId,
                name: "Chambre de Camille & Léo",
                wifiSsid: "Helvet-Home-2.4G",
                isOnline: true,
                firmwareVersion: "0.4.1",
                micStatus: "OK",
                maxVolumePct: 75,
                quietStartHour: 20,
                quietStartMinute: 0,
                quietEndHour: 7,
                quietEndMinute: 30,
                isQuietActive: false,
                waitForReplyBeforeNext: true,
                simPort: nil,
                myPeerNodeIdHex: "qa-box-1",
                contacts: contacts
            )
        ]
    }
}
#endif
