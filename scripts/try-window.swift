// Looks at and drives one process through the accessibility API, for
// try-window.sh, which compiles it and passes only a pid it started.
// It never asks for a permission: without one, it says so and stops.
import AppKit

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data("try-window: \(message)\n".utf8))
    exit(1)
}

func attribute<T>(_ element: AXUIElement, _ name: String) -> T? {
    var value: CFTypeRef?
    AXUIElementCopyAttributeValue(element, name as CFString, &value)
    return value as? T
}
func children(_ element: AXUIElement) -> [AXUIElement] { attribute(element, kAXChildrenAttribute) ?? [] }
func role(_ element: AXUIElement) -> String { attribute(element, kAXRoleAttribute) ?? "" }
func enabled(_ element: AXUIElement) -> Bool { attribute(element, kAXEnabledAttribute) ?? true }

/// Text of an attribute: empty if the element has none, nil if it could not be read.
func read(_ element: AXUIElement, _ key: String) -> String? {
    var value: CFTypeRef?
    let error = AXUIElementCopyAttributeValue(element, key as CFString, &value)
    if error == .noValue || error == .attributeUnsupported { return "" }
    return error == .success ? value as? String : nil
}

/// What an element is called: its title, or its description when it is an icon.
func name(_ element: AXUIElement) -> String {
    for key in [kAXTitleAttribute, kAXDescriptionAttribute] {
        if let text: String = attribute(element, key), !text.isEmpty { return text }
    }
    return ""
}

/// Every element below `element`, without going into the process table.
func below(_ element: AXUIElement) -> [AXUIElement] {
    children(element).flatMap { [$0] + (role($0) == kAXOutlineRole ? [] : below($0)) }
}

func texts(_ row: AXUIElement) -> [String] {
    below(row).compactMap { role($0) == kAXStaticTextRole ? attribute($0, kAXValueAttribute) : nil }
}

func check(_ error: AXError, _ what: String) {
    if error != .success { fail("\(what) failed (accessibility error \(error.rawValue))") }
}

/// Behind the lock screen macOS hides every window from the accessibility API,
/// and answers with the application itself instead. Menus still work.
let locked = (CGSessionCopyCurrentDictionary() as? [String: Any])?["CGSSessionScreenIsLocked"] as? Bool ?? false

let arguments = Array(CommandLine.arguments.dropFirst())
let command = arguments.first ?? ""

/// What the decision to press an element rests on. Nil is what could not be read.
struct Target {
    var role, subrole, name, action: String?
    /// Roles of what holds it, up to the application or, in a menu, the menu bar.
    var holders: [String]?
}

/// Whether pressing it is known to stay in this copy. Anything else may act on
/// real processes, launch items, other apps, the browser or the clipboard, and
/// what macOS adds to the menus can ask for a permission.
func staysInside(_ target: Target) -> Bool {
    guard let role = target.role, let subrole = target.subrole, let name = target.name, let action = target.action,
        let holders = target.holders else { return false }
    // The names of tabs and of one button end in a count.
    let plain = name.replacingOccurrences(of: #" \(\d+\)$"#, with: "", options: .regularExpression)
    if role == kAXMenuItemRole {
        return holders.last == kAXMenuBarRole && [
            "selectView:", "toggleHideMacOS:", "toggleHideApple:", "toggleMenuBarItem:", "getInfo:", "focusSearch:", "whatsNew:",
            "checkForUpdates:", "toggleAutomaticUpdates:", "chooseLanguage:", "orderFrontStandardAboutPanel:",
            "hide:", "terminate:", "performMiniaturize:", "performZoom:",
            // These only open the sheet that asks.
            "quitProcess:", "quitAndReopen:", "cleanUp:"].contains(action)
    }
    guard holders.last == kAXApplicationRole else { return false }
    if holders.contains(kAXSheetRole) {
        // A switch or a box has the name of what it acts on, so its role goes first.
        if role == kAXRadioButtonRole {
            return ["Leftovers", "Olvidados", "Unknown", "Desconocidos", "Startup", "Inicio automático"].contains(plain)
        }
        return role == kAXButtonRole && subrole != kAXSwitchSubrole && (
            ["OK", "Aceptar", "Cancel", "Cancelar", "Close", "Cerrar", "Done", "Listo", "Later", "Más tarde", "Not Now", "Ahora no", "Quit…", "Salir…"]
                .contains(name) || name.hasPrefix("Details of “") || name.hasPrefix("Detalles de “"))
    }
    guard holders.contains(kAXToolbarRole) && holders.contains(kAXWindowRole) else { return false }
    if role == kAXRadioButtonRole {
        return ["All", "Todos", "CPU", "Memory", "Memoria", "Disk", "Disco", "Network", "Red", "Energy", "Energía", "GPU"].contains(name)
    }
    // Both only open the sheet that asks.
    return role == kAXButtonRole && ["Quit", "Salir", "Clean Up", "Limpieza"].contains(plain)
}

if command == "self-test" {
    let window = [kAXWindowRole, kAXApplicationRole], bar = [kAXToolbarRole] + window, sheet = [kAXSheetRole] + window
    let menu = [kAXMenuRole, kAXMenuBarItemRole, kAXMenuBarRole]
    func target(_ role: String?, _ name: String?, _ holders: [String]?, action: String? = "", subrole: String? = "") -> Target {
        Target(role: role, subrole: subrole, name: name, action: action, holders: holders)
    }
    let button = kAXButtonRole, item = kAXMenuItemRole, box = kAXCheckBoxRole
    let inside = [target(button, "Quit", bar), target(button, "Limpieza (3)", bar), target(kAXRadioButtonRole, "CPU", bar),
        target(button, "Cancel", sheet), target(button, "Ahora no", sheet), target(button, "Quit…", sheet), target(button, "Details of “x”", sheet),
        target(kAXRadioButtonRole, "Startup (7)", sheet), target(item, "CPU", menu, action: "selectView:")]
    let refused = ["Quit", "Force Quit", "Quit and Reopen", "Turn Off", "Quit Ticked", "Salir", "Forzar salida", "Desactivar",
        "Reopen Now", "Update", "Copy", "new"].map { target(button, $0, sheet) } + [
        // Named after what they act on, which can have any name.
        target(box, "Done", sheet), target(box, "Done", sheet, subrole: kAXSwitchSubrole),
        target(button, "Done", sheet, subrole: kAXSwitchSubrole),
        // Out of the toolbar, or nobody knows where.
        target(button, "Quit", window), target(button, "OK", window), target(button, "Quit", nil),
        target(button, "Quit", [kAXToolbarRole, kAXWindowRole]), target(button, "Force Quit", bar), target(box, "CPU", bar),
        // Something could not be read.
        target(nil, "OK", sheet), target(button, nil, sheet), target(button, "OK", sheet, subrole: nil),
        target(item, "CPU", menu, action: nil),
        target(item, "Search the Web", menu, action: "searchWeb:"), target(item, "CPU", window, action: "selectView:")]
    for wrong in inside.filter({ !staysInside($0) }) { fail("self-test: refused \(wrong)") }
    for wrong in refused.filter(staysInside) { fail("self-test: allowed \(wrong)") }
    exit(0)
}

// pids FOLDER: the processes whose executable is inside, whatever name they
// give themselves, except this program.
if command == "pids" {
    var all = [pid_t](repeating: 0, count: 100_000)
    let count = proc_listallpids(&all, Int32(all.count * MemoryLayout<pid_t>.size))
    if count <= 0 { fail("the processes could not be listed") }
    for pid in all.prefix(Int(count)) {
        var path = [CChar](repeating: 0, count: 4096)
        guard proc_pidpath(pid, &path, UInt32(path.count)) > 0 else { continue }
        let text = String(cString: path)
        if text.hasPrefix(arguments[1] + "/") && !text.hasSuffix("/driver") { print(pid) }
    }
    exit(0)
}

if command == "permissions" {
    // Neither call shows a prompt, unlike the ones that request access.
    if !AXIsProcessTrusted() { fail("no Accessibility permission for the app that runs this shell") }
    if !CGPreflightScreenCaptureAccess() { fail("no Screen Recording permission for the app that runs this shell") }
    exit(0)
}

// measure SECONDS open|closed NAME=PID=LOG...: instructions, CPU and memory of
// each process, which adds a line to LOG on each refresh of its window.
if command == "measure" {
    // One refresh of the window in each sample, so that the median is that of a
    // usual refresh. Now and then one costs several times more, when processes
    // start or end, which moves the mean of a minute more than most changes do.
    let step = 2.0
    let closed = arguments.count > 2 && arguments[2] == "closed"
    guard arguments.count > 3, let seconds = Double(arguments[1]) else { fail("measure needs SECONDS and processes") }
    var timebase = mach_timebase_info_data_t()
    mach_timebase_info(&timebase)
    typealias Usage = (time: Double, instructions: Double, cpu: Double, memory: Double, refreshes: Int)
    func usage(_ pid: pid_t, _ log: String) -> Usage {
        var info = rusage_info_v4()
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) }
        }
        if result != 0 { fail("process \(pid) ended while it was measured") }
        guard let lines = try? String(contentsOfFile: log, encoding: .utf8) else { fail("cannot read \(log)") }
        let ticks = Double(info.ri_user_time + info.ri_system_time)
        return (Date().timeIntervalSince1970, Double(info.ri_instructions) / 1e6,
                ticks * Double(timebase.numer) / Double(timebase.denom) / 1e9, Double(info.ri_phys_footprint) / 1_048_576,
                lines.split(separator: "\n").filter { $0.hasPrefix("sample ") }.count)
    }
    func summary(_ values: [Double], _ unit: String) -> String {
        let sorted = values.sorted()
        // Between the two nearest values when it falls between them.
        let at = { (part: Double) -> Double in
            let place = part * Double(sorted.count - 1), below = Int(place)
            let above = min(below + 1, sorted.count - 1)
            return sorted[below] + (sorted[above] - sorted[below]) * (place - Double(below))
        }
        return String(format: "%.2f %@ (%.2f to %.2f, mean %.2f)", at(0.5), unit, at(0.25), at(0.75),
                      values.reduce(0, +) / Double(values.count))
    }
    let copies = arguments[3...].map { text -> (name: String, pid: pid_t, log: String) in
        let parts = text.split(separator: "=", maxSplits: 2)
        guard parts.count == 3, let pid = pid_t(parts[1]) else { fail("bad process \(text)") }
        return (String(parts[0]), pid, String(parts[2]))
    }
    let count = Int(seconds / step)
    let start = Date().timeIntervalSince1970 + step
    // Each copy is read halfway between two of its refreshes, which it logs.
    let first = copies.map { copy -> Double in
        var file = stat()
        guard stat(copy.log, &file) == 0 else { fail("no log of '\(copy.name)'") }
        let refreshed = Double(file.st_mtimespec.tv_sec) + Double(file.st_mtimespec.tv_nsec) / 1e9
        return start + step - (start - refreshed - step / 2).truncatingRemainder(dividingBy: step)
    }
    let readings = (0...count).flatMap { turn in copies.indices.map { (copy: $0, time: first[$0] + Double(turn) * step) } }
    var last = [Usage?](repeating: nil, count: copies.count)
    var instructions = copies.map { _ in [Double]() }, cpu = instructions, memory = instructions
    var refreshes = copies.map { _ in [Int]() }
    for reading in readings.sorted(by: { $0.time < $1.time }) {
        Thread.sleep(forTimeInterval: max(0, reading.time - Date().timeIntervalSince1970))
        let index = reading.copy, now = usage(copies[index].pid, copies[index].log)
        if let before = last[index] {
            instructions[index].append((now.instructions - before.instructions) / (now.time - before.time))
            cpu[index].append((now.cpu - before.cpu) / (now.time - before.time) * 100)
            memory[index].append(now.memory)
            refreshes[index].append(now.refreshes - before.refreshes)
        }
        last[index] = now
    }
    print("median (middle half of the samples, mean) of \(count) samples of \(Int(step)) s; 100 % is one core")
    let unit = "million instructions/s"
    for (index, copy) in copies.enumerated() {
        print("\(copy.name): \(summary(instructions[index], unit)), "
            + "CPU \(summary(cpu[index], "%")), memory \(summary(memory[index], "MiB"))")
    }
    if copies.count == 2 {
        let difference = { (values: [[Double]]) in zip(values[0], values[1]).map { $0 - $1 } }
        print("\(copies[0].name) minus \(copies[1].name): \(summary(difference(instructions), unit)), "
            + "CPU \(summary(difference(cpu), "%")), memory \(summary(difference(memory), "MiB"))")
    }
    // A covered window is not refreshed, and a late refresh can put two in one
    // sample, or move all of them to where the samples are cut.
    let expected = closed ? 0 : 1
    var valid = true
    for (index, copy) in copies.enumerated() {
        let right = refreshes[index].filter { $0 == expected }.count
        print("\(copy.name): \(right) of \(count) samples held \(closed ? "no" : "one") refresh")
        valid = valid && (closed ? right == count : right * 10 >= count * 9)
    }
    if !valid {
        fail("NOT VALID: " + (closed ? "a window was refreshed as if it were open"
            : "a window was covered, hidden or slow, or its refreshes came late; measure again"))
    }
    exit(0)
}

guard arguments.count >= 2, let pid = pid_t(arguments[1]) else { fail("missing process") }
let app = AXUIElementCreateApplication(pid)
AXUIElementSetMessagingTimeout(app, 10)

alarm(30)  // No answer may keep the caller waiting for ever.

// window PID main|sheet: the window number that screencapture wants.
if command == "window" {
    let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    let own = all.filter { $0[kCGWindowOwnerPID as String] as? pid_t == pid && $0[kCGWindowLayer as String] as? Int == 0 }
    func area(_ window: [String: Any]) -> Double {
        let bounds = window[kCGWindowBounds as String] as? [String: Double] ?? [:]
        return (bounds["Width"] ?? 0) * (bounds["Height"] ?? 0)
    }
    let main = own.max { area($0) < area($1) }?[kCGWindowNumber as String] as? Int
    // The list goes from front to back.
    let front = own.first?[kCGWindowNumber as String] as? Int
    guard let main, let front else { fail("no window on screen") }
    if arguments[2] == "sheet" && front == main { fail("no sheet or second window in front of the main one") }
    print(arguments[2] == "sheet" ? front : main)
    exit(0)
}

let windows = (attribute(app, kAXWindowsAttribute) as [AXUIElement]? ?? []).filter { role($0) == kAXWindowRole }
let window = windows.first { below($0).contains { role($0) == kAXOutlineRole } }
/// The sheet that takes the clicks: a sheet can open another one over itself.
func topSheet(_ element: AXUIElement) -> AXUIElement? {
    children(element).first { role($0) == kAXSheetRole }.map { topSheet($0) ?? $0 }
}
let sheet = window.flatMap(topSheet)

/// The main window, for what cannot be done without it.
func mainWindow() -> AXUIElement {
    if let window { return window }
    fail(locked ? "the screen is locked, so the window is out of reach" : "the main window is not there")
}

/// The items of the menu bar with the names of the menus that lead to them.
func menuItems(_ element: AXUIElement, _ path: [String] = []) -> [(element: AXUIElement, path: [String])] {
    children(element).flatMap { child -> [(element: AXUIElement, path: [String])] in
        if role(child) == kAXMenuRole { return menuItems(child, path) }
        let own = path + [name(child)]
        let inside = menuItems(child, own)
        return inside.isEmpty ? [(child, own)] : inside
    }
}
func menuBar() -> [(element: AXUIElement, path: [String])] {
    guard let bar: AXUIElement = attribute(app, kAXMenuBarAttribute) else { return [] }
    // The first menu is Apple's, which can restart the Mac.
    return children(bar).dropFirst().flatMap { menuItems($0, [name($0)]) }
}

let pressable = [kAXButtonRole, kAXRadioButtonRole, kAXCheckBoxRole, kAXPopUpButtonRole, kAXMenuButtonRole,
    kAXDisclosureTriangleRole, "AXLink"]
func controls() -> [AXUIElement] {
    // An open sheet takes every click of the window.
    return (sheet.map { [$0] } ?? windows).flatMap(below).filter { pressable.contains(role($0)) }
}

func outline() -> AXUIElement { below(mainWindow()).first { role($0) == kAXOutlineRole }! }
func rows() -> [AXUIElement] { attribute(outline(), kAXRowsAttribute) ?? [] }

/// Reads now all that the decision needs, from the element itself.
func target(_ element: AXUIElement) -> Target {
    var holders: [String]? = [], holder = element
    while let count = holders?.count, holders?.last != kAXApplicationRole, holders?.last != kAXMenuBarRole {
        guard count < 50, let next: AXUIElement = attribute(holder, kAXParentAttribute),
            let role = read(next, kAXRoleAttribute) else { holders = nil; break }
        holders?.append(role)
        holder = next
    }
    let title = read(element, kAXTitleAttribute)
    return Target(role: read(element, kAXRoleAttribute), subrole: read(element, kAXSubroleAttribute),
        name: title == "" ? read(element, kAXDescriptionAttribute) : title,
        action: read(element, kAXIdentifierAttribute), holders: holders)
}

/// The icon that the copy has in the menu bar.
func menuBarItem() -> AXUIElement {
    guard let bar: AXUIElement = attribute(app, "AXExtrasMenuBar"), let item = children(bar).first else {
        fail("the copy has no menu bar item")
    }
    return item
}

switch command {
case "close":
    guard let button: AXUIElement = attribute(mainWindow(), kAXCloseButtonAttribute) else { fail("no close button") }
    check(AXUIElementPerformAction(button, kAXPressAction as CFString), "closing the window")
case "menu":
    // The menu takes the clicks of the whole Mac while it is open, so it is
    // this program that closes it, SECONDS later.
    guard arguments.count == 3, let seconds = Double(arguments[2]), seconds > 0, seconds <= 120 else {
        fail("menu needs SECONDS, up to 120")
    }
    alarm(UInt32(seconds) + 30)
    let item = menuBarItem()
    print("icon: “\(name(item))”")
    // The call does not return while the menu is open.
    DispatchQueue.global().async { AXUIElementPerformAction(item, kAXPressAction as CFString) }
    Thread.sleep(forTimeInterval: seconds)
    guard let menu = children(item).first else { fail("the menu did not open") }
    for row in children(menu) {
        print("  “\(name(row))” | \(read(row, kAXDescriptionAttribute) ?? "?")\(enabled(row) ? "" : " disabled")")
    }
    check(AXUIElementPerformAction(menu, kAXCancelAction as CFString), "closing the menu")
case "place":
    guard arguments.count == 4, let x = Double(arguments[2]), let y = Double(arguments[3]) else { fail("place needs X Y") }
    var point = CGPoint(x: x, y: y)
    check(AXUIElementSetAttributeValue(mainWindow(), kAXPositionAttribute as CFString, AXValueCreate(.cgPoint, &point)!), "moving")
    check(AXUIElementPerformAction(mainWindow(), kAXRaiseAction as CFString), "raising the window")
case "look":
    print(window == nil ? "Window out of reach\(locked ? ": the screen is locked" : "")"
        : sheet == nil ? "Window, no sheet open:" : "Sheet open:")
    for control in controls() where !name(control).isEmpty {
        let value: NSNumber? = attribute(control, kAXValueAttribute)
        print("  \(role(control).dropFirst(2)) “\(name(control))”"
            + (value == 1 ? " on" : "") + (enabled(control) ? "" : " disabled")
            + (staysInside(target(control)) ? "" : " needs --outside"))
    }
    if let sheet {
        print("Text:")
        below(sheet).filter { [kAXStaticTextRole, kAXTextAreaRole].contains(role($0)) }
            .forEach { print("  \(attribute($0, kAXValueAttribute) ?? "")") }
    }
    _ = menuBar()  // AppKit brings the marks up to date a moment after a first look.
    usleep(300_000)
    print("Menus (what is not listed needs --outside):")
    for (item, path) in menuBar() where staysInside(target(item)) {
        let mark: String? = attribute(item, kAXMenuItemMarkCharAttribute)
        print("  \(path.joined(separator: " > "))" + (mark == nil ? "" : " on") + (enabled(item) ? "" : " disabled"))
    }
    if window == nil { break }
    let all = rows()
    print("Rows (\(all.count), first 30):")
    all.prefix(30).forEach { print("  \(texts($0).joined(separator: " | "))") }
case "press":
    let label = arguments[2], outside = arguments.contains("--outside")
    var found = controls().filter { name($0) == label }.map { (element: $0, menu: false) }
    if found.isEmpty {
        found = menuBar().filter { $0.path.joined(separator: " > ") == label || $0.path.last == label }
            .map { (element: $0.element, menu: true) }
    }
    guard let (element, menu) = found.first else { fail("nothing to press is called “\(label)”; see look\(locked ? ". The screen is locked, so only menu items can be pressed" : "")") }
    if found.count > 1 { fail("\(found.count) things are called “\(label)”; give the whole menu path") }
    // AppKit enables an item a moment after what it depends on has changed.
    let limit = Date(timeIntervalSinceNow: 3)
    while !enabled(element) && Date() < limit {
        usleep(100_000)
        if menu { _ = menuBar() }
    }
    // Decided here, on what it is now, and not on what was open when it was found.
    if !outside && !staysInside(target(element)) {
        fail("“\(label)” may act outside this copy: on real processes, other apps, the browser or the clipboard. "
            + "Add --outside only when what it acts on is yours")
    }
    if !enabled(element) { fail("“\(label)” is disabled") }
    check(AXUIElementPerformAction(element, kAXPressAction as CFString), "pressing “\(label)”")
case "row":
    let wanted = arguments[2], action = arguments.count > 3 ? arguments[3] : "select"
    // An app and its main process often share the name; only one can open.
    func matches() -> [AXUIElement] {
        rows().filter { row in
            texts(row).contains(wanted)
                && (action == "select" || below(row).contains { role($0) == kAXDisclosureTriangleRole })
        }
    }
    // The table follows a search a moment later.
    var found = matches()
    let limit = Date(timeIntervalSinceNow: 3)
    while found.count != 1 && Date() < limit {
        usleep(100_000)
        found = matches()
    }
    guard let row = found.first else { fail("no row has a cell that says “\(wanted)”") }
    if found.count > 1 { fail("\(found.count) rows say “\(wanted)”; search for a PID, then use the PID") }
    switch action {
    case "select":
        check(AXUIElementSetAttributeValue(outline(), kAXSelectedRowsAttribute as CFString, [row] as CFArray), "selecting")
        if attribute(row, kAXSelectedAttribute) != true { fail("the row was not selected") }
    case "expand", "collapse":
        let open = action == "expand"
        check(AXUIElementSetAttributeValue(row, kAXDisclosingAttribute as CFString, open as CFBoolean), action)
        if attribute(row, kAXDisclosingAttribute) != open { fail("the row did not \(action)") }
    default: fail("a row can select, expand or collapse")
    }
case "search":
    guard let field = below(mainWindow()).first(where: { attribute($0, kAXSubroleAttribute) == kAXSearchFieldSubrole }) else {
        fail("the search field is not there")
    }
    check(AXUIElementSetAttributeValue(field, kAXValueAttribute as CFString, arguments[2] as CFString), "typing")
    check(AXUIElementPerformAction(field, kAXConfirmAction as CFString), "searching")
default: fail("unknown command \(command)")
}
