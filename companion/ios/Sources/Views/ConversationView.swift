import SwiftUI

/// Tactile voice conversation echoing the physical Coucou console:
/// - **Vert Écouter** circular play controls with 28-bar waveforms & tabular durations.
/// - **Rouge Parler** 72×72 pt tactile push-to-talk dock anchored above safe area.
struct ConversationView: View {
    @Bindable var store: CoucouAppStore
    let contactID: UUID

    @State private var isRecording = false
    @State private var recordingSeconds = 0
    @State private var playingMessageID: UUID?
    @State private var recordTimer: Timer?

    private var contact: FamilyContactItem? {
        store.conversations.first(where: { $0.id == contactID })
    }

    var body: some View {
        VStack(spacing: 0) {
            if let contact {
                if !contact.isOnline {
                    HStack(spacing: 10) {
                        Image(systemName: "wifi.slash")
                            .foregroundStyle(CoucouTheme.statusOffline)
                        Text("\(contact.name) semble débranchée ou sans Wi-Fi. Vos messages partiront dès son retour.")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.inkPrimary)
                        Spacer()
                    }
                    .padding(12)
                    .background(CoucouTheme.statusOffline.opacity(0.12))
                }

                ScrollView {
                    LazyVStack(spacing: 12) {
                        if contact.messages.isEmpty {
                            VStack(spacing: 14) {
                                CoucouHaloAvatar(name: contact.name, color: contact.color, size: 68)
                                Text("Aucun message pour l’instant")
                                    .font(.headline)
                                    .fontDesign(.rounded)
                                    .foregroundStyle(CoucouTheme.inkPrimary)
                                Text("Maintenez le bouton rouge ci-dessous pour envoyer votre premier coucou.")
                                    .font(.subheadline)
                                    .foregroundStyle(CoucouTheme.inkSecondary)
                                    .multilineTextAlignment(.center)
                            }
                            .padding(.top, 56)
                            .padding(.horizontal, 32)
                        } else {
                            ForEach(contact.messages) { msg in
                                VoiceBubbleRow(
                                    message: msg,
                                    accentColor: contact.color.uiColor,
                                    isPlaying: playingMessageID == msg.id
                                ) {
                                    if playingMessageID == msg.id {
                                        IOSVoiceAudioEngine.shared.stopPlayback()
                                        playingMessageID = nil
                                    } else if !msg.pcmSamples.isEmpty {
                                        playingMessageID = msg.id
                                        store.markPlayed(contactID: contact.id, messageID: msg.id)
                                        IOSVoiceAudioEngine.shared.play(pcm: msg.pcmSamples) {
                                            if playingMessageID == msg.id {
                                                playingMessageID = nil
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    .padding(16)
                }
                .refreshable {
                    await store.syncAll()
                }
                .task {
                    await store.syncAll()
                }

                Divider().overlay(CoucouTheme.hairline)

                // Tactile Push-to-Talk Dock
                VStack(spacing: 10) {
                    if isRecording {
                        HStack(spacing: 8) {
                            Circle()
                                .fill(CoucouTheme.talkRedFill)
                                .frame(width: 8, height: 8)
                            Text("Enregistrement • 0:\(String(format: "%02d", recordingSeconds)) / 1:00")
                                .font(.subheadline.weight(.semibold).monospacedDigit())
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                        }
                    } else {
                        Text("Appuyez pour parler (ou maintenez)")
                            .font(.footnote)
                            .foregroundStyle(CoucouTheme.inkSecondary)
                    }

                    Button {
                        toggleTalk(to: contact.id)
                    } label: {
                        ZStack {
                            Circle()
                                .fill(CoucouTheme.talkRedFill)
                                .frame(width: 72, height: 72)
                                .shadow(color: Color.black.opacity(0.12), radius: 8, y: 3)
                            Image(systemName: isRecording ? "stop.fill" : "mic.fill")
                                .font(.title2.weight(.bold))
                                .foregroundStyle(.white)
                        }
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(isRecording ? "Arrêter et envoyer le message vocal" : "Enregistrer un message vocal")
                }
                .padding(.vertical, 16)
                .frame(maxWidth: .infinity)
                .background(CoucouTheme.surface)
            }
        }
        .background(CoucouTheme.canvas)
        .navigationTitle(contact?.name ?? "Conversation")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func toggleTalk(to id: UUID) {
        if !isRecording {
            isRecording = true
            recordingSeconds = 1
            Task {
                let started = await IOSVoiceAudioEngine.shared.startRecording()
                if !started {
                    recordTimer?.invalidate()
                    recordTimer = nil
                    isRecording = false
                    recordingSeconds = 0
                }
            }
            recordTimer?.invalidate()
            recordTimer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in
                Task { @MainActor in
                    if recordingSeconds < 60 {
                        recordingSeconds += 1
                    } else {
                        toggleTalk(to: id)
                    }
                }
            }
        } else {
            recordTimer?.invalidate()
            recordTimer = nil
            let secs = recordingSeconds
            let capturedPcm = IOSVoiceAudioEngine.shared.stopRecording()
            isRecording = false
            recordingSeconds = 0
            store.sendVoiceMessage(to: id, durationSeconds: secs, pcmSamples: capturedPcm)
        }
    }
}

private struct VoiceBubbleRow: View {
    let message: VoiceMessageItem
    let accentColor: Color
    let isPlaying: Bool
    let onPlayToggle: () -> Void

    var body: some View {
        HStack {
            if !message.isIncoming { Spacer(minLength: 44) }

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 12) {
                    Button(action: onPlayToggle) {
                        Circle()
                            .fill(CoucouTheme.listenGreenFill)
                            .frame(width: 48, height: 48)
                            .overlay(
                                Image(systemName: isPlaying ? "pause.fill" : "play.fill")
                                    .font(.headline)
                                    .foregroundStyle(.white)
                            )
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(isPlaying ? "Mettre en pause" : "Écouter le vocal")

                    VoiceWaveformView(
                        peaks: message.waveform,
                        progress: isPlaying ? 0.6 : 0.0,
                        activeColor: message.isIncoming ? accentColor : CoucouTheme.listenGreenGlyph
                    )

                    Text(Self.formatDuration(message.durationSeconds))
                        .font(.subheadline.weight(.semibold).monospacedDigit())
                        .foregroundStyle(CoucouTheme.inkPrimary)
                        .lineLimit(1)
                        .fixedSize(horizontal: true, vertical: false)
                        .layoutPriority(1)
                }

                HStack(spacing: 6) {
                    Text(message.createdAt, style: .time)
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(CoucouTheme.inkTertiary)
                        .lineLimit(1)
                    Spacer()
                    if !message.isIncoming {
                        Label(
                            message.deliveryState.rawValue,
                            systemImage: message.deliveryState == .queued ? "clock.fill" : "checkmark.circle.fill"
                        )
                        .font(.caption)
                        .lineLimit(1)
                        .foregroundStyle(
                            message.deliveryState == .queued
                            ? CoucouTheme.statusOffline
                            : (message.deliveryState == .played ? CoucouTheme.statusOnline : CoucouTheme.inkSecondary)
                        )
                    } else if message.isUnread {
                        Text("Nouveau")
                            .font(.caption.bold())
                            .foregroundStyle(CoucouTheme.listenGreenGlyph)
                            .lineLimit(1)
                    }
                }
            }
            .padding(14)
            .background(CoucouTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(CoucouTheme.hairline, lineWidth: 1)
            )

            if message.isIncoming { Spacer(minLength: 44) }
        }
    }

    private static func formatDuration(_ seconds: Int) -> String {
        let clamped = max(0, seconds)
        let mins = clamped / 60
        let secs = clamped % 60
        return "\(mins):\(String(format: "%02d", secs))"
    }
}
