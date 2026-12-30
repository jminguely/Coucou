import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Tactile voice conversation echoing the physical Coucou console:
/// - Bottom-anchored scroll (`.defaultScrollAnchor(.bottom)`) with hidden TabBar so new messages
///   appear immediately on entry.
/// - Sticky "Écouter les X nouveaux" sequential playback banner (like the box's Green button).
/// - High-contrast Light & Dark Mode bubbles (tinted sent, emerald-accented unread, calm read),
///   real-time animated waveform progress, and calendar day separators.
/// - Hybrid Red "Parler" button:
///   - Hold >= 0.45 s & release = Push-to-Talk (slide > 70 pt away to cancel)
///   - Quick tap < 0.45 s = Hands-Free mode (tap Stop/Send or Cancel)
struct ConversationView: View {
    @Bindable var store: CoucouAppStore
    let contactID: UUID
    @Environment(\.dismiss) private var dismiss

    private enum RecordMode: Equatable {
        case idle
        case holding(startedAt: Date, willCancel: Bool)
        case handsFree
    }

    @State private var recordMode: RecordMode = .idle
    @State private var recordingSeconds = 0
    @State private var recordTimer: Timer?
    @State private var dragOffset: CGSize = .zero

    @State private var playingMessageID: UUID?
    @State private var playbackProgress: Double = 0.0
    @State private var playQueue: [UUID] = []

    private let bottomAnchorID = "coucou-conversation-bottom"
    private let pttThresholdSeconds: TimeInterval = 0.45
    private let cancelDragThreshold: CGFloat = 72

    private var contact: FamilyContactItem? {
        store.conversations.first(where: { $0.id == contactID })
    }

    private var isManagedBox: Bool {
        store.managedBoxes.contains(where: { $0.id == contactID })
    }

    private var isRecording: Bool {
        recordMode != .idle
    }

    private var isCancellingDrag: Bool {
        if case .holding(_, let willCancel) = recordMode { return willCancel }
        return false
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
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    .padding(12)
                    .background(CoucouTheme.statusOffline.opacity(0.14))
                }

                let unreadMsgs = contact.messages.filter { $0.isIncoming && $0.isUnread }
                if !unreadMsgs.isEmpty {
                    unreadPlaybackBanner(count: unreadMsgs.count) {
                        playUnreadSequentially(unreadMsgs, for: contact.id)
                    }
                }

                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(spacing: 12) {
                            if contact.messages.isEmpty {
                                VStack(spacing: 14) {
                                    CoucouHaloAvatar(
                                        name: contact.name,
                                        color: contact.color,
                                        secondaryColor: contact.secondaryColor,
                                        size: 68
                                    )
                                    Text("Aucun message pour l’instant")
                                        .font(.headline)
                                        .fontDesign(.rounded)
                                        .foregroundStyle(CoucouTheme.inkPrimary)
                                    Text("Maintenez le bouton rouge pour parler (ou appuyez brièvement pour le mode mains-libres).")
                                        .font(.subheadline)
                                        .foregroundStyle(CoucouTheme.inkSecondary)
                                        .multilineTextAlignment(.center)
                                }
                                .padding(.top, 56)
                                .padding(.horizontal, 32)
                            } else {
                                ForEach(Array(contact.messages.enumerated()), id: \.element.id) { idx, msg in
                                    if shouldShowDayHeader(at: idx, in: contact.messages) {
                                        daySeparator(for: msg.createdAt)
                                    }
                                    VoiceBubbleRow(
                                        message: msg,
                                        accentColor: contact.color.uiColor,
                                        isPlaying: playingMessageID == msg.id,
                                        progress: playingMessageID == msg.id ? playbackProgress : 0.0
                                    ) {
                                        playQueue.removeAll()
                                        togglePlay(message: msg, contactID: contact.id)
                                    }
                                    .id(msg.id)
                                }
                                Color.clear
                                    .frame(height: 4)
                                    .id(bottomAnchorID)
                            }
                        }
                        .padding(.horizontal, 16)
                        .padding(.top, 12)
                        .padding(.bottom, 16)
                    }
                    .defaultScrollAnchor(.bottom)
                    .refreshable {
                        await store.syncAll()
                    }
                    .onChange(of: contact.messages.count) { _, _ in
                        withAnimation(.easeOut(duration: 0.25)) {
                            proxy.scrollTo(bottomAnchorID, anchor: .bottom)
                        }
                    }
                    .onChange(of: playingMessageID) { _, newID in
                        if let newID {
                            withAnimation(.easeInOut(duration: 0.25)) {
                                proxy.scrollTo(newID, anchor: .center)
                            }
                        }
                    }
                }
                .task {
                    await store.syncAll()
                }

                Divider().overlay(CoucouTheme.hairline)

                talkDock(for: contact.id)
            }
        }
        .background(CoucouTheme.canvas)
        .navigationTitle(contact?.name ?? "Conversation")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .toolbar {
            if isManagedBox {
                ToolbarItem(placement: .topBarTrailing) {
                    NavigationLink {
                        BoxDetailView(store: store, boxID: contactID)
                    } label: {
                        Image(systemName: "gearshape")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(CoucouTheme.inkPrimary)
                            .frame(minWidth: 44, minHeight: 44)
                    }
                    .accessibilityLabel("Réglages de la boîte")
                }
            }
        }
        .onChange(of: contact == nil) { _, gone in
            if gone { dismiss() }
        }
        .onDisappear {
            cancelRecording(silent: true)
            IOSVoiceAudioEngine.shared.stopPlayback()
            playingMessageID = nil
            playbackProgress = 0
            playQueue.removeAll()
        }
    }

    // MARK: - Sticky Unread Play-All Banner

    private func unreadPlaybackBanner(count: Int, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: playQueue.isEmpty ? "play.circle.fill" : "waveform")
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(.white)
                Text(
                    count == 1
                    ? "Écouter le nouveau message"
                    : "Écouter les \(count) nouveaux messages"
                )
                .font(.subheadline.weight(.semibold))
                .fontDesign(.rounded)
                .foregroundStyle(.white)
                Spacer(minLength: 0)
                Image(systemName: "chevron.right")
                    .font(.caption.bold())
                    .foregroundStyle(.white.opacity(0.8))
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 11)
            .background(CoucouTheme.listenGreenFill)
        }
        .buttonStyle(.plain)
    }

    // MARK: - Hybrid Push-to-Talk & Hands-Free Red Dock

    private func talkDock(for id: UUID) -> some View {
        VStack(spacing: 10) {
            Group {
                switch recordMode {
                case .idle:
                    Text("Maintenez pour parler • Appuyez pour mains-libres")
                        .font(.footnote)
                        .foregroundStyle(CoucouTheme.inkSecondary)
                case .holding(_, let willCancel):
                    if willCancel {
                        Label("Relâcher pour annuler", systemImage: "trash.fill")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(CoucouTheme.critical)
                    } else {
                        HStack(spacing: 8) {
                            Circle()
                                .fill(CoucouTheme.talkRedFill)
                                .frame(width: 8, height: 8)
                            Text("\(recordingSeconds / 60):\(String(format: "%02d", recordingSeconds % 60)) • Glissez pour annuler")
                                .font(.subheadline.weight(.semibold).monospacedDigit())
                                .foregroundStyle(CoucouTheme.talkRedGlyph)
                        }
                    }
                case .handsFree:
                    HStack(spacing: 8) {
                        Circle()
                            .fill(CoucouTheme.talkRedFill)
                            .frame(width: 8, height: 8)
                        Text("Enregistrement • \(recordingSeconds / 60):\(String(format: "%02d", recordingSeconds % 60)) / 1:00")
                            .font(.subheadline.weight(.semibold).monospacedDigit())
                            .foregroundStyle(CoucouTheme.talkRedGlyph)
                    }
                }
            }
            .animation(.easeInOut(duration: 0.15), value: recordMode)

            ZStack {
                if recordMode == .handsFree {
                    HStack {
                        Button {
                            cancelRecording(silent: false)
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "trash.fill")
                                Text("Annuler")
                            }
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(CoucouTheme.inkSecondary)
                            .padding(.horizontal, 16)
                            .padding(.vertical, 11)
                            .background(CoucouTheme.surfaceSubtle, in: Capsule())
                        }
                        .buttonStyle(.plain)
                        Spacer()
                    }
                    .padding(.horizontal, 24)
                    .transition(.opacity.combined(with: .scale(scale: 0.92)))
                }

                // Hybrid PTT + Tap-to-Toggle Red Arcade Button
                ZStack {
                    if isRecording {
                        Circle()
                            .stroke(
                                (isCancellingDrag ? CoucouTheme.inkTertiary : CoucouTheme.talkRedFill).opacity(0.32),
                                lineWidth: 5
                            )
                            .frame(width: 88, height: 88)
                    }
                    Circle()
                        .fill(isCancellingDrag ? CoucouTheme.inkTertiary : CoucouTheme.talkRedFill)
                        .frame(width: 72, height: 72)
                        .shadow(color: Color.black.opacity(0.18), radius: 8, y: 3)
                    Image(systemName: buttonIconName)
                        .font(.title2.weight(.bold))
                        .foregroundStyle(.white)
                }
                .scaleEffect(isRecording ? 1.07 : 1.0)
                .offset(x: clampedDragOffset(dragOffset.width), y: clampedDragOffset(dragOffset.height))
                .animation(.spring(response: 0.22, dampingFraction: 0.72), value: isRecording)
                .animation(.easeOut(duration: 0.12), value: isCancellingDrag)
                .contentShape(Circle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { value in
                            handleButtonTouchChanged(translation: value.translation, contactID: id)
                        }
                        .onEnded { value in
                            handleButtonTouchEnded(translation: value.translation, contactID: id)
                        }
                )
                .accessibilityAddTraits(.isButton)
                .accessibilityLabel(
                    recordMode == .handsFree
                    ? "Arrêter et envoyer le message vocal"
                    : "Maintenir pour parler ou appuyer pour enregistrer"
                )
            }
            .frame(height: 88)
        }
        .padding(.top, 12)
        .padding(.bottom, 14)
        .frame(maxWidth: .infinity)
        .background(CoucouTheme.surface)
    }

    private var buttonIconName: String {
        switch recordMode {
        case .idle: "mic.fill"
        case .holding(_, let willCancel): willCancel ? "trash.fill" : "waveform"
        case .handsFree: "paperplane.fill"
        }
    }

    private func clampedDragOffset(_ delta: CGFloat) -> CGFloat {
        max(-34, min(34, delta * 0.4))
    }

    // MARK: - Hybrid Recording Gesture Logic

    private func handleButtonTouchChanged(translation: CGSize, contactID: UUID) {
        switch recordMode {
        case .idle:
            beginRecording(for: contactID)
        case .holding(let startedAt, let prevCancel):
            dragOffset = translation
            let dist = hypot(translation.width, translation.height)
            let nowCancel = dist >= cancelDragThreshold
            if nowCancel != prevCancel {
                triggerHaptic(nowCancel ? .warning : .light)
                recordMode = .holding(startedAt: startedAt, willCancel: nowCancel)
            }
        case .handsFree:
            break
        }
    }

    private func handleButtonTouchEnded(translation: CGSize, contactID: UUID) {
        dragOffset = .zero
        switch recordMode {
        case .idle:
            break
        case .holding(let startedAt, let willCancel):
            let dist = hypot(translation.width, translation.height)
            if willCancel || dist >= cancelDragThreshold {
                cancelRecording(silent: false)
                return
            }
            let elapsed = Date().timeIntervalSince(startedAt)
            if elapsed < pttThresholdSeconds {
                // Quick tap -> seamlessly stay in Hands-Free recording mode!
                triggerHaptic(.light)
                recordMode = .handsFree
            } else {
                // Held & spoken -> Push-to-Talk send on release (identical to physical box!)
                finishAndSendRecording(to: contactID)
            }
        case .handsFree:
            // Second tap in hands-free mode -> stop & send!
            finishAndSendRecording(to: contactID)
        }
    }

    private func beginRecording(for contactID: UUID) {
        IOSVoiceAudioEngine.shared.stopPlayback()
        playingMessageID = nil
        playbackProgress = 0
        playQueue.removeAll()

        triggerHaptic(.medium)
        recordMode = .holding(startedAt: Date(), willCancel: false)
        recordingSeconds = 1

        Task {
            let started = await IOSVoiceAudioEngine.shared.startRecording()
            if !started {
                cancelRecording(silent: true)
                return
            }
            if recordMode == .idle {
                // User already cancelled/released while permission prompt was shown -> avoid hot-mic leak.
                _ = IOSVoiceAudioEngine.shared.stopRecording()
            }
        }

        recordTimer?.invalidate()
        recordTimer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in
            Task { @MainActor in
                if recordingSeconds < 60 {
                    recordingSeconds += 1
                } else {
                    finishAndSendRecording(to: contactID)
                }
            }
        }
    }

    private func finishAndSendRecording(to contactID: UUID) {
        recordTimer?.invalidate()
        recordTimer = nil
        let secs = max(1, recordingSeconds)
        let capturedPcm = IOSVoiceAudioEngine.shared.stopRecording()
        recordMode = .idle
        recordingSeconds = 0
        dragOffset = .zero
        guard !capturedPcm.isEmpty else {
            triggerHaptic(.warning)
            return
        }
        triggerHaptic(.success)
        store.sendVoiceMessage(to: contactID, durationSeconds: secs, pcmSamples: capturedPcm)
    }

    private func cancelRecording(silent: Bool) {
        recordTimer?.invalidate()
        recordTimer = nil
        _ = IOSVoiceAudioEngine.shared.stopRecording()
        recordMode = .idle
        recordingSeconds = 0
        dragOffset = .zero
        if !silent {
            triggerHaptic(.warning)
        }
    }

    // MARK: - Playback & Sequential Unread Queue

    private func playUnreadSequentially(_ unread: [VoiceMessageItem], for contactID: UUID) {
        guard let first = unread.first else { return }
        playQueue = unread.dropFirst().map(\.id)
        startPlayback(of: first, contactID: contactID)
    }

    private func togglePlay(message: VoiceMessageItem, contactID: UUID) {
        if playingMessageID == message.id {
            IOSVoiceAudioEngine.shared.stopPlayback()
            playingMessageID = nil
            playbackProgress = 0
        } else {
            startPlayback(of: message, contactID: contactID)
        }
    }

    private func startPlayback(of message: VoiceMessageItem, contactID: UUID) {
        let samples = message.pcmSamples.isEmpty
            ? store.loadPcmForPlayback(message: message)
            : message.pcmSamples
        guard !samples.isEmpty else {
            advanceQueueIfNeeded(contactID: contactID)
            return
        }
        playingMessageID = message.id
        playbackProgress = 0.02
        store.markPlayed(contactID: contactID, messageID: message.id)
        IOSVoiceAudioEngine.shared.play(
            pcm: samples,
            onProgress: { frac in
                if playingMessageID == message.id {
                    playbackProgress = frac
                }
            },
            onFinished: {
                if playingMessageID == message.id {
                    playingMessageID = nil
                    playbackProgress = 0
                    advanceQueueIfNeeded(contactID: contactID)
                }
            }
        )
    }

    private func advanceQueueIfNeeded(contactID: UUID) {
        guard !playQueue.isEmpty, let contact else { return }
        let nextID = playQueue.removeFirst()
        if let nextMsg = contact.messages.first(where: { $0.id == nextID }) {
            startPlayback(of: nextMsg, contactID: contactID)
        }
    }

    // MARK: - Day Separators & Haptics

    private func shouldShowDayHeader(at index: Int, in messages: [VoiceMessageItem]) -> Bool {
        if index == 0 { return true }
        return !Calendar.current.isDate(messages[index].createdAt, inSameDayAs: messages[index - 1].createdAt)
    }

    private func daySeparator(for date: Date) -> some View {
        let cal = Calendar.current
        let label: String
        if cal.isDateInToday(date) {
            label = "Aujourd’hui"
        } else if cal.isDateInYesterday(date) {
            label = "Hier"
        } else {
            label = date.formatted(.dateTime.day().month(.abbreviated))
        }
        return Text(label)
            .font(.caption.weight(.semibold))
            .foregroundStyle(CoucouTheme.inkTertiary)
            .padding(.horizontal, 12)
            .padding(.vertical, 4)
            .background(CoucouTheme.surfaceSubtle, in: Capsule())
            .padding(.vertical, 4)
    }

    private enum HapticKind { case light, medium, success, warning }

    private func triggerHaptic(_ kind: HapticKind) {
        #if canImport(UIKit)
        switch kind {
        case .light:
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
        case .medium:
            UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        case .success:
            UINotificationFeedbackGenerator().notificationOccurred(.success)
        case .warning:
            UINotificationFeedbackGenerator().notificationOccurred(.warning)
        }
        #else
        _ = kind
        #endif
    }
}

private struct VoiceBubbleRow: View {
    let message: VoiceMessageItem
    let accentColor: Color
    let isPlaying: Bool
    let progress: Double
    let onPlayToggle: () -> Void

    private var bubbleFill: Color {
        if !message.isIncoming {
            return CoucouTheme.sentBubbleFill
        }
        return message.isUnread ? CoucouTheme.unreadBubbleFill : CoucouTheme.surface
    }

    private var bubbleBorder: Color {
        if !message.isIncoming {
            return CoucouTheme.sentBubbleBorder
        }
        return message.isUnread ? CoucouTheme.listenGreenGlyph.opacity(0.75) : CoucouTheme.hairline
    }

    var body: some View {
        HStack {
            if !message.isIncoming { Spacer(minLength: 42) }

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 12) {
                    Button(action: onPlayToggle) {
                        Circle()
                            .fill(CoucouTheme.listenGreenFill)
                            .frame(width: 46, height: 46)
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
                        progress: progress,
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
                        HStack(spacing: 5) {
                            Circle()
                                .fill(CoucouTheme.listenGreenGlyph)
                                .frame(width: 7, height: 7)
                            Text("Nouveau")
                                .font(.caption.bold())
                                .foregroundStyle(CoucouTheme.listenGreenGlyph)
                        }
                        .lineLimit(1)
                    }
                }
            }
            .padding(14)
            .background(bubbleFill, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .stroke(bubbleBorder, lineWidth: message.isIncoming && message.isUnread ? 1.5 : 1)
            )

            if message.isIncoming { Spacer(minLength: 42) }
        }
    }

    private static func formatDuration(_ seconds: Int) -> String {
        let clamped = max(0, seconds)
        let mins = clamped / 60
        let secs = clamped % 60
        return "\(mins):\(String(format: "%02d", secs))"
    }
}
