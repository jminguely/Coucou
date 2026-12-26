import BackgroundTasks
import Foundation
import UserNotifications
#if canImport(UIKit)
import UIKit
#endif

/// 100 % local, zero-server iPhone notification & background pull scheduler.
/// Uses Apple's `UNUserNotificationCenter` + `BGAppRefreshTask` so incoming E2EE voices
/// trigger real iOS notifications & app icon badges without any external push server.
final class CoucouNotificationManager: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
    static let shared = CoucouNotificationManager()
    static let backgroundRefreshTaskID = "ch.helvet.coucou.refresh"

    private let defaults = UserDefaults.standard
    private let lastBgDateKey = "coucou.bg.lastRefreshDate.v1"
    private let lastBgSummaryKey = "coucou.bg.lastRefreshSummary.v1"
    private let bgCountKey = "coucou.bg.refreshCount.v1"
    private let lastScheduleErrorKey = "coucou.bg.lastScheduleError.v1"

    private override init() {
        super.init()
    }

    func configure() {
        UNUserNotificationCenter.current().delegate = self
    }

    /// Requests alert, sound, and badge permissions just-in-time once the user has paired a box.
    func requestAuthorizationIfNeeded() {
        let center = UNUserNotificationCenter.current()
        center.getNotificationSettings { settings in
            guard settings.authorizationStatus == .notDetermined else { return }
            center.requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
        }
    }

    /// Posts a local notification and awaits XPC delivery to `usernoted` (critical during `BGAppRefreshTask`
    /// so iOS does not suspend the process before the banner/sound is queued).
    func notifyNewVoiceAsync(from senderName: String, durationSeconds: Int, msgId: UUID, unreadTotal: Int) async {
        let content = UNMutableNotificationContent()
        content.title = senderName
        let secs = max(1, durationSeconds)
        let formatted = "\(secs / 60):\(String(format: "%02d", secs % 60))"
        content.body = "Nouveau message vocal • \(formatted)"
        content.sound = .default
        content.badge = NSNumber(value: max(0, unreadTotal))

        let request = UNNotificationRequest(
            identifier: "coucou-voice-\(msgId.uuidString.lowercased())",
            content: content,
            trigger: nil
        )
        try? await UNUserNotificationCenter.current().add(request)
    }

    /// Fire-and-forget convenience wrapper for foreground callers.
    func notifyNewVoice(from senderName: String, durationSeconds: Int, msgId: UUID, unreadTotal: Int) {
        Task {
            await notifyNewVoiceAsync(
                from: senderName,
                durationSeconds: durationSeconds,
                msgId: msgId,
                unreadTotal: unreadTotal
            )
        }
    }

    /// Synchronizes the Home Screen app icon badge and awaits completion.
    func updateBadgeAsync(unreadTotal: Int) async {
        let count = max(0, unreadTotal)
        try? await UNUserNotificationCenter.current().setBadgeCount(count)
        if count == 0 {
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        }
    }

    /// Fire-and-forget convenience wrapper for foreground callers.
    func updateBadge(unreadTotal: Int) {
        Task {
            await updateBadgeAsync(unreadTotal: unreadTotal)
        }
    }

    /// Schedules an iOS `BGAppRefreshTask` so iOS periodically wakes Coucou to pull new voices over `iroh`.
    func scheduleBackgroundRefresh() {
        let request = BGAppRefreshTaskRequest(identifier: Self.backgroundRefreshTaskID)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        do {
            try BGTaskScheduler.shared.submit(request)
            defaults.removeObject(forKey: lastScheduleErrorKey)
        } catch {
            defaults.set(error.localizedDescription, forKey: lastScheduleErrorKey)
        }
    }

    /// Records local-only diagnostic info for the most recent `BGAppRefreshTask` wake.
    func recordBackgroundRefresh(summary: String) {
        defaults.set(Date().timeIntervalSince1970, forKey: lastBgDateKey)
        defaults.set(summary, forKey: lastBgSummaryKey)
        let prev = defaults.integer(forKey: bgCountKey)
        defaults.set(prev + 1, forKey: bgCountKey)
    }

    var lastBackgroundRefreshDate: Date? {
        let ts = defaults.double(forKey: lastBgDateKey)
        return ts > 0 ? Date(timeIntervalSince1970: ts) : nil
    }

    var lastBackgroundRefreshSummary: String? {
        defaults.string(forKey: lastBgSummaryKey)
    }

    var backgroundRefreshCount: Int {
        defaults.integer(forKey: bgCountKey)
    }

    var lastScheduleError: String? {
        defaults.string(forKey: lastScheduleErrorKey)
    }

    func fetchNotificationStatus() async -> (authorized: Bool, label: String) {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        switch settings.authorizationStatus {
        case .authorized, .provisional, .ephemeral:
            return (true, "Autorisées")
        case .denied:
            return (false, "Désactivées dans Réglages")
        case .notDetermined:
            return (false, "Non demandées")
        @unknown default:
            return (false, "Inconnu")
        }
    }

    @MainActor
    func backgroundRefreshStatus() -> (enabled: Bool, label: String) {
        #if canImport(UIKit)
        switch UIApplication.shared.backgroundRefreshStatus {
        case .available:
            return (true, "Activée")
        case .denied:
            return (false, "Désactivée dans Réglages")
        case .restricted:
            return (false, "Restreinte par iOS")
        @unknown default:
            return (false, "Inconnu")
        }
        #else
        return (true, "Activée")
        #endif
    }

    // Show a clean banner + sound even while Coucou is open on another screen.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .sound, .badge])
    }
}
