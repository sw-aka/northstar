import AppKit
import SwiftUI

struct MenuChoice<Selection: Hashable>: Identifiable, Equatable {
    let title: String
    let value: Selection
    var enabled = true
    var id: Selection { value }
}

/// AppKit retains a complete control surface inside grouped SwiftUI forms.
struct ChoiceMenu<Selection: Hashable>: View {
    let title: String
    let value: String
    @Binding var selection: Selection
    let options: [MenuChoice<Selection>]
    var separatorAfter: Int? = nil

    init(_ title: String, value: String, selection: Binding<Selection>, options: [MenuChoice<Selection>], separatorAfter: Int? = nil) {
        self.title = title; self.value = value; _selection = selection
        self.options = options; self.separatorAfter = separatorAfter
    }
    var body: some View {
        NativeChoicePopUp(title: title, value: value, selection: $selection,
                         options: options, separatorAfter: separatorAfter)
            .frame(width: 240, height: 36)
    }
}

struct MenuAction {
    let id: String
    let title: String
    var enabled = true
    var destructive = false
    var startsGroup = false
    let action: @MainActor () -> Void

    init(_ id: String, title: String, enabled: Bool = true, destructive: Bool = false,
         startsGroup: Bool = false, action: @escaping @MainActor () -> Void) {
        self.id = id; self.title = title; self.enabled = enabled
        self.destructive = destructive; self.startsGroup = startsGroup; self.action = action
    }
    fileprivate var signature: ActionSignature {
        ActionSignature(id: id, title: title, enabled: enabled, destructive: destructive, startsGroup: startsGroup)
    }
}

struct ActionMenu: View {
    let title: String
    var systemImage: String?
    var accessibilityLabel: String?
    let actions: [MenuAction]

    init(_ title: String, systemImage: String? = nil, accessibilityLabel: String? = nil, actions: [MenuAction]) {
        self.title = title; self.systemImage = systemImage
        self.accessibilityLabel = accessibilityLabel; self.actions = actions
    }
    var body: some View {
        NativeActionPopUp(title: title, systemImage: systemImage,
                          accessibilityLabel: accessibilityLabel ?? title, actions: actions)
            .frame(width: systemImage == nil ? 110 : 120, height: 36)
    }
}

extension View {
    func revealOnKeyboardFocus() -> some View { modifier(FocusRevealModifier()) }
}

private struct FocusRevealModifier: ViewModifier {
    @FocusState private var focused: Bool

    func body(content: Content) -> some View {
        content.focused($focused)
            .background {
                NativeFocusReveal(focused: focused)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
    }
}

private struct NativeFocusReveal: NSViewRepresentable {
    let focused: Bool

    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> FocusMarkerView {
        let view = FocusMarkerView()
        view.setAccessibilityElement(false)
        return view
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: FocusMarkerView, context: Context) -> CGSize? {
        CGSize(width: proposal.width ?? 0, height: proposal.height ?? 0)
    }
    func updateNSView(_ view: FocusMarkerView, context: Context) {
        let coordinator = context.coordinator
        guard coordinator.focused != focused else { return }
        coordinator.focused = focused
        coordinator.generation &+= 1
        guard focused else { return }
        let generation = coordinator.generation
        // Reveal after this focus update, without retaining detached views
        // or allowing an older queued reveal to follow a newer focus change.
        DispatchQueue.main.async { [weak view, weak coordinator] in
            guard let view, let coordinator, coordinator.focused,
                  coordinator.generation == generation,
                  view.window?.isKeyWindow == true,
                  view.bounds.width > 0, view.bounds.height > 0 else { return }
            view.scrollToVisible(view.bounds.insetBy(dx: -4, dy: -4))
        }
    }
    @MainActor final class Coordinator {
        var focused = false
        var generation = 0
    }
}

private final class FocusMarkerView: NSView {
    override var acceptsFirstResponder: Bool { false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

private final class RevealingPopUpButton: NSPopUpButton {
    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted {
            // AppKit controls embedded in a SwiftUI Form can receive keyboard
            // focus below its viewport. Include room for the native focus ring.
            scrollToVisible(bounds.insetBy(dx: -4, dy: -4))
        }
        return accepted
    }
}

@MainActor private func nativeMenuButton(pullsDown: Bool) -> NSPopUpButton {
    let button = RevealingPopUpButton(frame: .zero, pullsDown: pullsDown)
    button.controlSize = .large
    button.font = .systemFont(ofSize: NSFont.systemFontSize(for: .large))
    button.isBordered = true
    button.alignment = .center
    button.lineBreakMode = .byTruncatingMiddle
    if #available(macOS 26.0, *) { button.bezelStyle = .glass }
    else { button.bezelStyle = .push }
    button.setContentHuggingPriority(.defaultLow, for: .horizontal)
    button.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    return button
}

private final class ChoiceValue<Value>: NSObject {
    let value: Value
    init(_ value: Value) { self.value = value }
}

private struct NativeChoicePopUp<Selection: Hashable>: NSViewRepresentable {
    let title: String
    let value: String
    @Binding var selection: Selection
    let options: [MenuChoice<Selection>]
    let separatorAfter: Int?
    @Environment(\.isEnabled) private var enabled

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSPopUpButton {
        let button = nativeMenuButton(pullsDown: false)
        button.target = context.coordinator
        button.action = #selector(Coordinator.choose(_:))
        context.coordinator.button = button
        return button
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSPopUpButton, context: Context) -> CGSize? {
        CGSize(width: proposal.width ?? 240, height: proposal.height ?? 36)
    }
    func updateNSView(_ button: NSPopUpButton, context: Context) {
        context.coordinator.parent = self
        context.coordinator.chosen = nil
        button.isEnabled = enabled
        button.setAccessibilityLabel(title)
        button.toolTip = options.first { $0.value == selection }?.title ?? value
        context.coordinator.render(button)
    }
    @MainActor final class Coordinator: NSObject, NSMenuDelegate {
        var parent: NativeChoicePopUp
        weak var button: NSPopUpButton?
        /// Stays on screen until the next update confirms or reverts it.
        /// Going back to the old value first would flash.
        var chosen: Selection?
        var selection: Selection { chosen ?? parent.selection }
        var renderedOptions: [MenuChoice<Selection>]?
        var renderedSeparator: Int?
        var tracking = false
        init(_ parent: NativeChoicePopUp) { self.parent = parent }

        func render(_ button: NSPopUpButton) {
            if tracking {
                // Preserve the actual open menu and its stable values while a
                // country/device catalog changes underneath it.
                for item in button.itemArray {
                    guard let choice = item.representedObject as? ChoiceValue<Selection> else { continue }
                    item.isEnabled = parent.options.first { $0.value == choice.value }?.enabled ?? false
                }
                return
            }
            if renderedOptions != parent.options || renderedSeparator != parent.separatorAfter {
                let menu = NSMenu(title: parent.title)
                menu.autoenablesItems = false; menu.delegate = self
                for (index, option) in parent.options.enumerated() {
                    let item = NSMenuItem(title: option.title, action: nil, keyEquivalent: "")
                    item.representedObject = ChoiceValue(option.value)
                    item.isEnabled = option.enabled
                    menu.addItem(item)
                    if parent.separatorAfter == index + 1 { menu.addItem(.separator()) }
                }
                button.menu = menu
                renderedOptions = parent.options; renderedSeparator = parent.separatorAfter
            }
            reconcile(button)
        }
        func reconcile(_ button: NSPopUpButton) {
            if let index = button.itemArray.firstIndex(where: {
                ($0.representedObject as? ChoiceValue<Selection>)?.value == selection
            }), button.indexOfSelectedItem != index { button.selectItem(at: index) }
        }
        @objc func choose(_ sender: NSPopUpButton) {
            guard sender.isEnabled,
                  let choice = sender.selectedItem?.representedObject as? ChoiceValue<Selection>,
                  let current = parent.options.first(where: { $0.value == choice.value }), current.enabled,
                  selection != choice.value else { return reconcile(sender) }
            chosen = choice.value
            parent.selection = choice.value
        }
        func menuWillOpen(_ menu: NSMenu) { tracking = true }
        func menuDidClose(_ menu: NSMenu) {
            tracking = false
            // Native item actions are delivered after menuDidClose. Rebuild on
            // the next turn so the action still identifies the item clicked.
            DispatchQueue.main.async { [weak self] in
                guard let self, let button else { return }
                render(button)
            }
        }
    }
}

private struct ActionSignature: Equatable {
    let id: String
    let title: String
    let enabled: Bool
    let destructive: Bool
    let startsGroup: Bool
}

private struct NativeActionPopUp: NSViewRepresentable {
    let title: String
    let systemImage: String?
    let accessibilityLabel: String
    let actions: [MenuAction]
    @Environment(\.isEnabled) private var enabled

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSPopUpButton {
        let button = nativeMenuButton(pullsDown: true)
        button.imagePosition = systemImage == nil ? .noImage : .imageLeading
        button.target = context.coordinator
        button.action = #selector(Coordinator.choose(_:))
        context.coordinator.button = button
        return button
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSPopUpButton, context: Context) -> CGSize? {
        CGSize(width: proposal.width ?? 120, height: proposal.height ?? 36)
    }
    func updateNSView(_ button: NSPopUpButton, context: Context) {
        context.coordinator.parent = self
        button.isEnabled = enabled && !actions.isEmpty
        button.setAccessibilityLabel(accessibilityLabel)
        button.toolTip = accessibilityLabel
        context.coordinator.render(button)
    }
    @MainActor final class Coordinator: NSObject, NSMenuDelegate {
        var parent: NativeActionPopUp
        weak var button: NSPopUpButton?
        var renderedActions: [ActionSignature]?
        var renderedTitle: String?
        var renderedImage: String?
        var tracking = false
        init(_ parent: NativeActionPopUp) { self.parent = parent }

        func render(_ button: NSPopUpButton) {
            if tracking {
                for item in button.itemArray {
                    guard let id = item.representedObject as? String else { continue }
                    item.isEnabled = parent.actions.first { $0.id == id }?.enabled ?? false
                }
                return
            }
            let signature = parent.actions.map(\.signature)
            if renderedActions != signature || renderedTitle != parent.title || renderedImage != parent.systemImage {
                let menu = NSMenu(title: parent.title)
                menu.autoenablesItems = false; menu.delegate = self
                let header = NSMenuItem(title: parent.title, action: nil, keyEquivalent: "")
                header.isHidden = true
                if let symbol = parent.systemImage {
                    header.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)?
                        .withSymbolConfiguration(.init(pointSize: 14, weight: .regular))
                }
                menu.addItem(header)
                for action in parent.actions {
                    if action.startsGroup && menu.items.count > 1 { menu.addItem(.separator()) }
                    let item = NSMenuItem(title: action.title, action: nil, keyEquivalent: "")
                    item.representedObject = action.id; item.isEnabled = action.enabled
                    if action.destructive {
                        item.attributedTitle = NSAttributedString(string: action.title, attributes: [.foregroundColor: NSColor.systemRed])
                    }
                    menu.addItem(item)
                }
                button.menu = menu
                renderedActions = signature; renderedTitle = parent.title; renderedImage = parent.systemImage
            }
            button.selectItem(at: 0)
        }
        @objc func choose(_ sender: NSPopUpButton) {
            defer { sender.selectItem(at: 0) }
            guard sender.isEnabled, let id = sender.selectedItem?.representedObject as? String,
                  let action = parent.actions.first(where: { $0.id == id }), action.enabled else { return }
            action.action()
        }
        func menuWillOpen(_ menu: NSMenu) { tracking = true }
        func menuDidClose(_ menu: NSMenu) {
            tracking = false
            DispatchQueue.main.async { [weak self] in
                guard let self, let button else { return }
                render(button)
            }
        }
    }
}
