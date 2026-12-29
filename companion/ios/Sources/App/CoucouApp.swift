import BackgroundTasks
import SwiftUI

@main
struct CoucouApp: App {
    @State private var store = CoucouAppStore()

    init() {
        #if DEBUG
        if !HelvetQALaunchConfig.current.isActive {
            CoucouNotificationManager.shared.configure()
        }
        #else
        CoucouNotificationManager.shared.configure()
        #endif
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
            .preferredColorScheme(qaPreferredColorScheme)
        }
        .backgroundTask(.appRefresh(CoucouNotificationManager.backgroundRefreshTaskID)) {
            await store.performBackgroundSync()
            CoucouNotificationManager.shared.scheduleBackgroundRefresh()
        }
    }

    private var qaPreferredColorScheme: ColorScheme? {
        #if DEBUG
        return HelvetQALaunchConfig.current.preferredColorScheme
        #else
        return nil
        #endif
    }
}
