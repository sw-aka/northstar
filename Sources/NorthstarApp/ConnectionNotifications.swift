import Foundation
import UserNotifications
import NorthstarCore

@MainActor
final class ConnectionNotifications: NSObject, UNUserNotificationCenterDelegate {
    private lazy var center = UNUserNotificationCenter.current()
    private var openFiles: (() -> Void)?
    private static let filesID = "northstar-files"
    private var openUpdate: (() -> Void)?
    private static let updateID = "northstar-update"
    func filesWaiting(open: @escaping () -> Void) {
        center.delegate = self; openFiles = open
        post("Files are waiting", "A Meshnet device wants to send you files. Open Northstar to save or decline them.", id: Self.filesID)
    }
    func updateAvailable(_ version: String, open: @escaping () -> Void) {
        center.delegate = self; openUpdate = open
        post("Update available", "Northstar \(version) is ready to download.", id: Self.updateID)
    }
    func problem(_ message: String) {
        center.delegate = self
        post("Northstar needs attention", message, id: "northstar-problem")
    }
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let id = response.notification.request.identifier
        await MainActor.run { if id == Self.filesID { openFiles?() } else if id == Self.updateID { openUpdate?() } }
    }
    func requestPermission() async throws -> Bool {
        center.delegate = self
        return try await center.requestAuthorization(options: [.alert, .sound])
    }
    func update(from previous: ServiceStatus?, to current: ServiceStatus) {
        guard let previous else { return }
        center.delegate = self
        if previous.vpnConnected != current.vpnConnected {
            if current.vpnConnected { post("VPN connected", current.country.map { "Connected to \($0)." } ?? "Your VPN connection is ready.", id: "northstar-vpn") }
            else if current.vpn == "paused" { post("VPN paused", "The VPN will reconnect when the pause ends.", id: "northstar-vpn") }
            else { post(current.vpnDesired == true ? "VPN connection interrupted" : "VPN disconnected", current.vpnDesired == true ? "Northstar is reconnecting." : "The VPN connection has stopped.", id: "northstar-vpn") }
        }
        if previous.meshEnabled != current.meshEnabled {
            post(current.meshEnabled ? "Meshnet is on" : current.meshRequested ? "Meshnet connection interrupted" : "Meshnet is off", current.meshEnabled ? "Your Meshnet connection is ready." : current.meshRequested ? "Northstar is reconnecting." : "Meshnet has stopped.", id: "northstar-meshnet")
        }
    }
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound])
    }
    private func post(_ title: String, _ body: String, id: String) {
        let content = UNMutableNotificationContent(); content.title = title; content.body = body; content.sound = .default
        let request = UNNotificationRequest(identifier: id, content: content, trigger: nil)
        Task { try? await center.add(request) }
    }
}
