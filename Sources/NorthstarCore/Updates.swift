import Foundation

/// A public release number, MAJOR.MINOR.PATCH. Development builds have none.
public struct ReleaseVersion: Comparable, Hashable, Sendable, CustomStringConvertible {
    public let major: Int, minor: Int, patch: Int
    /// Strict, because the version becomes part of a download address.
    public init?(_ text: String) {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3, parts.allSatisfy({ part in
            (1...6).contains(part.count) && part.utf8.allSatisfy { (48...57).contains($0) } && (part == "0" || part.first != "0")
        }) else { return nil }
        major = Int(parts[0])!; minor = Int(parts[1])!; patch = Int(parts[2])!
    }
    public var description: String { "\(major).\(minor).\(patch)" }
    public static func < (a: Self, b: Self) -> Bool { (a.major, a.minor, a.patch) < (b.major, b.minor, b.patch) }
}

/// The GitHub repository whose releases a build updates from.
public struct ReleaseRepository: Equatable, Sendable {
    let name: String
    /// OWNER/NAME, set when the app is packaged. Builds without it have no updates.
    public init?(_ name: String) {
        guard name.wholeMatch(of: /[A-Za-z0-9][A-Za-z0-9-]*\/[A-Za-z0-9][A-Za-z0-9._-]*/) != nil else { return nil }
        self.name = name
    }
    var releases: URL { URL(string: "https://github.com/\(name)/releases")! }
    /// Redirects to the page of the newest release. Unlike GitHub's API it has no
    /// hourly limit per address, which people behind one VPN server would share.
    public var latestPage: URL { releases.appendingPathComponent("latest") }
    /// Reads the release from the page `latestPage` leads to.
    public func release(at page: URL) -> AppRelease? {
        guard page.scheme == "https", page.host == "github.com",
              page.deletingLastPathComponent().path == releases.path + "/tag",
              page.lastPathComponent.hasPrefix("v"),
              let version = ReleaseVersion(String(page.lastPathComponent.dropFirst())) else { return nil }
        return AppRelease(repository: self, version: version)
    }
}

/// A published release of Northstar.
public struct AppRelease: Equatable, Sendable {
    let repository: ReleaseRepository
    public let version: ReleaseVersion
    /// Markdown, or nil when it could not be loaded.
    public var notes: String?
    public init(repository: ReleaseRepository, version: ReleaseVersion, notes: String? = nil) {
        self.repository = repository; self.version = version; self.notes = notes
    }
    public var page: URL { repository.releases.appendingPathComponent("tag/v\(version)") }
    public var archive: URL { repository.releases.appendingPathComponent("download/v\(version)/Northstar-\(version).zip") }
    public var notesAddress: URL { URL(string: "https://api.github.com/repos/\(repository.name)/releases/tags/v\(version)")! }
}

/// The parts of Markdown that release notes use.
public enum ReleaseNotesBlock: Equatable, Sendable {
    case heading(String), bullet(String), paragraph(String)

    public static func parse(_ markdown: String) -> [Self] {
        var blocks: [Self] = []
        var continues = false
        for raw in markdown.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty { continues = false; continue }
            let marks = line.prefix { $0 == "#" }.count
            if (1...6).contains(marks), line.dropFirst(marks).first == " " {
                blocks.append(.heading(line.dropFirst(marks).trimmingCharacters(in: .whitespaces)))
                continues = false
            } else if line.hasPrefix("- ") || line.hasPrefix("* ") {
                blocks.append(.bullet(line.dropFirst(2).trimmingCharacters(in: .whitespaces)))
                continues = true
            } else if continues, let last = blocks.popLast() {
                switch last {
                case .heading(let text): blocks.append(.heading(text + " " + line))
                case .bullet(let text): blocks.append(.bullet(text + " " + line))
                case .paragraph(let text): blocks.append(.paragraph(text + " " + line))
                }
            } else {
                blocks.append(.paragraph(line)); continues = true
            }
        }
        return blocks
    }
}
