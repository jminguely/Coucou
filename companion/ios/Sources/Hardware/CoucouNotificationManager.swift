import BackgroundTasks
import Foundation
import UserNotifications

/// 100 % local, zero-server iPhone notification & background pull scheduler.
/// Uses Apple's `UNUserNotificationCenter` + `BGAppRefreshTask` so incoming E2EE voices
/// trigger real iOS notifications & app icon badges without any external push server.
final class CoucouNotificationManager: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
    static let shared = CoucouNotificationManager()
    static let backgroundRefreshTaskID = "ch.helvet.coucou.refresh"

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

    /// Posts a local notification for a newly arrived incoming voice message.
    /// The message UUID is used as the request identifier so repeated syncs never duplicate alerts.
    func notifyNewVoice(from senderName: String, durationSeconds: Int, msgId: UUID, unreadTotal: Int) {
        let content = UNMutableNotificationContent()
        content.title = senderName
        let secs = max(1, durationSeconds)
        content.body = "Nouveau message vocal • 0:\(String(format: "%02d", secs))"
        content.sound = .default
        content.badge = NSNumber(value: max(0, unreadTotal))

        let request = UNNotificationRequest(
            identifier: "coucou-voice-\(msgId.uuidString.lowercased())",
            content: content,
            trigger: nil
        )
        UNUserNotificationCenter.current().add(request, withCompletionHandler: nil)
    }

    /// Synchronizes the Home Screen app icon badge with the exact number of unread voices.
    func updateBadge(unreadTotal: Int) {
        let count = max(0, unreadTotal)
        UNUserNotificationCenter.current().setBadgeCount(count) { _ in }
        if count == 0 {
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        }
    }

    /// Schedules an iOS `BGAppRefreshTask` so iOS periodically wakes Coucou to pull new voices over `iroh`.
    func scheduleBackgroundRefresh() {
        let request = BGAppRefreshTaskRequest(identifier: Self.backgroundRefreshTaskID)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        do {
            try BGTaskScheduler.shared.submit(request)
        } catch {
            // Ignored on iOS Simulator or when Background App Refresh is disabled in Settings.
        }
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
