import AppKit
import AuthenticationServices
import NorthstarCore

@MainActor
final class BrowserLogin: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var session: ASWebAuthenticationSession?
    private var sessionID: UUID?
    private var continuation: CheckedContinuation<URL, Error>?
    func authenticate(_ url: URL) async throws -> URL {
        guard session == nil else { throw ClientError("login_in_progress", "Sign-in is already open.") }
        let id = UUID(); sessionID = id
        return try await withCheckedThrowingContinuation { continuation in
            self.continuation = continuation
            let session = ASWebAuthenticationSession(url: url, callbackURLScheme: "nordvpn") { [weak self] callback, error in
                Task { @MainActor in
                    guard let self else { return }
                    if let failure = error as? ASWebAuthenticationSessionError, failure.code == .canceledLogin {
                        self.finish(.failure(ClientError("login_canceled", "Sign-in was canceled.")), for: id)
                    } else if error == nil, let callback, callback.scheme == "nordvpn", callback.host == "login" {
                        self.finish(.success(callback), for: id)
                    } else { self.finish(.failure(ClientError("login_failed", "Browser sign-in could not be completed.")), for: id) }
                }
            }
            session.presentationContextProvider = self
            session.prefersEphemeralWebBrowserSession = true
            self.session = session
            if !session.start() { finish(.failure(ClientError("login_failed", "Browser sign-in could not be opened.")), for: id) }
        }
    }
    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        NSApp.keyWindow ?? NSApp.mainWindow ?? ASPresentationAnchor()
    }
    func cancel() {
        guard let id = sessionID else { return }
        let current = session
        finish(.failure(ClientError("login_canceled", "Sign-in was canceled.")), for: id)
        current?.cancel()
    }
    private func finish(_ result: Result<URL, Error>, for id: UUID) {
        guard sessionID == id else { return }
        sessionID = nil
        let pending = continuation
        continuation = nil; session = nil
        pending?.resume(with: result)
    }
}
