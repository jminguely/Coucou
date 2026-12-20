import SwiftUI

@main
struct CoucouApp: App {
    @State private var store = CoucouAppStore()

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
    }
}
