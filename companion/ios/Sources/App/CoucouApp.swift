import BackgroundTasks
import SwiftUI

@main
struct CoucouApp: App {
    @State private var store = CoucouAppStore()

    init() {
        CoucouNotificationManager.shared.configure()
    }

    var body: some Scene {
        WindowGroup {
            Group {
                if store.hasCompletedOnboarding {
                    MainTabView(store: store)
                } else {
                    OnboardingWelcomeView(store: store)
                }
            }
            .tint(CoucouTheme.inkPrimary)
        }
        .backgroundTask(.appRefresh(CoucouNotificationManager.backgroundRefreshTaskID)) {
            CoucouNotificationManager.shared.scheduleBackgroundRefresh()
            await store.performBackgroundSync()
        }
    }
}
