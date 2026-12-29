import XCTest

@MainActor
final class CoucouQATourUITests: XCTestCase {
    private var outDir: URL?

    override func setUpWithError() throws {
        continueAfterFailure = false
        if let path = ProcessInfo.processInfo.environment["HELVET_QA_OUT_DIR"], !path.isEmpty {
            let url = URL(fileURLWithPath: path, isDirectory: true)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            outDir = url
        }
    }

    func testSeededTourAndEmptyOnboarding() throws {
        // 1. Seeded main flow
        let app = XCUIApplication()
        app.launchArguments = ["--helvet-qa-seed"]
        app.launch()

        let firstCard = app.descendants(matching: .any)["helvet.home.card.0"].firstMatch
        XCTAssertTrue(firstCard.waitForExistence(timeout: 10), "Expected seeded conversation card")
        usleep(350_000)
        capture("01_home")

        // 2. Conversation
        firstCard.tap()
        usleep(500_000)
        capture("02_conversation")

        // 3. Box settings (gear button in nav bar for admin box)
        let settingsBtn = app.navigationBars.buttons.matching(NSPredicate(format: "label CONTAINS[c] 'Réglages' OR identifier == 'helvet.conversation.settings'")).firstMatch
        if settingsBtn.waitForExistence(timeout: 3) {
            settingsBtn.tap()
            usleep(500_000)
            capture("03_box_detail")
        }

        // 4. Empty onboarding flow
        app.terminate()
        let emptyApp = XCUIApplication()
        emptyApp.launchArguments = ["--helvet-qa-empty"]
        emptyApp.launch()

        let welcome = emptyApp.descendants(matching: .any)["helvet.onboarding.welcome"].firstMatch
        XCTAssertTrue(welcome.waitForExistence(timeout: 8), "Expected onboarding welcome heading")
        usleep(350_000)
        capture("04_onboarding_empty")
    }

    private func capture(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        if let outDir {
            let fileURL = outDir.appendingPathComponent("\(name).png")
            try? screenshot.pngRepresentation.write(to: fileURL, options: .atomic)
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
