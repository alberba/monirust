//! The optional menu bar item: an icon whose menu says how busy the Mac is,
//! and the way back to a window that was closed.
//!
//! Nothing is read and no timer exists while the menu is closed. While it is
//! open its own timer runs in the common modes, as a menu tracks the mouse in
//! a run-loop mode of its own, and the figures come from
//! [`Controller::menu_usage`].

use std::cell::RefCell;

use monirust::busiest::{self, Reader, Usage};
use monirust::format::{self, MISSING};
use monirust::sys::MemoryStats;
use monirust::texts;
use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{AnyThread, ClassType, DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSAttributedStringNSStringDrawing, NSColor, NSFont,
    NSFontAttributeName, NSFontWeightRegular, NSForegroundColorAttributeName, NSImage, NSMenu,
    NSMenuDelegate, NSMenuItem, NSMutableParagraphStyle, NSParagraphStyleAttributeName,
    NSStatusBar, NSStatusItem, NSTextAlignment, NSTextTab, NSVariableStatusItemLength,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSDictionary, NSInteger, NSMutableAttributedString, NSRange,
    NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer, ns_string,
};

use super::controller::Controller;
use super::lang::ns;

/// Seconds from the opening of the menu to the first reading, so that the
/// menu is on screen before anything is read.
const FIRST: f64 = 0.05;
/// Seconds from a reading that is only a baseline to the next one.
const BASELINE: f64 = 1.0;
/// Seconds between readings after that.
const INTERVAL: f64 = 2.0;
/// Where the figures end, in points. It is the same for every row, so the menu
/// keeps its width whatever they say.
const WIDTH: f64 = 230.0;
/// Between a name and its figure, at least.
const GAP: f64 = 16.0;

/// A row with a figure on the right, and what it says now.
struct Line {
    item: Retained<NSMenuItem>,
    shown: RefCell<(String, String)>,
}

impl Line {
    fn new(mtm: MainThreadMarker) -> Self {
        let item = NSMenuItem::new(mtm);
        item.setEnabled(false);
        Line {
            item,
            shown: RefCell::default(),
        }
    }

    /// Writes the row, unless it says the same already.
    fn set(&self, name: &str, figure: &str) {
        let now = (name.to_owned(), figure.to_owned());
        if *self.shown.borrow() == now {
            return;
        }
        self.item
            .setAttributedTitle(Some(&title(name, figure, self.item.isEnabled())));
        let spoken = NSString::from_str(&format!("{name}: {figure}"));
        self.item.setAccessibilityLabel(Some(&spoken));
        *self.shown.borrow_mut() = now;
    }
}

/// `name` on the left and `figure` on the right, both in one row of the menu.
fn title(name: &str, figure: &str, enabled: bool) -> Retained<NSMutableAttributedString> {
    let menu_font = NSFont::menuFontOfSize(0.0);
    // SAFETY: reading an AppKit constant.
    let weight = unsafe { NSFontWeightRegular };
    let digits = NSFont::monospacedDigitSystemFontOfSize_weight(menu_font.pointSize(), weight);
    let room = WIDTH - GAP - width(figure, &digits);
    let name = fitting(name, |text| width(text, &menu_font) <= room);

    let style = NSMutableParagraphStyle::new();
    // SAFETY: a tab stop takes no options.
    let stop = unsafe {
        NSTextTab::initWithTextAlignment_location_options(
            NSTextTab::alloc(),
            NSTextAlignment::Right,
            WIDTH,
            &NSDictionary::new(),
        )
    };
    style.setTabStops(Some(&NSArray::from_retained_slice(&[stop])));

    let text = NSString::from_str(&format!("{name}\t{figure}"));
    let start = NSString::from_str(&name).length();
    let all = NSRange::new(0, text.length());
    let right = NSRange::new(start, text.length() - start);
    let title =
        NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &text);
    // SAFETY: AppKit attribute names and values of the documented types, over
    // ranges of the text.
    unsafe {
        title.addAttribute_value_range(NSParagraphStyleAttributeName, &style, all);
        title.addAttribute_value_range(NSFontAttributeName, &menu_font, all);
        title.addAttribute_value_range(NSFontAttributeName, &digits, right);
        // A row that cannot be picked is not dimmed, as it is there to be
        // read. The menu colours the others, also while highlighted.
        if !enabled {
            let color = NSColor::labelColor();
            title.addAttribute_value_range(NSForegroundColorAttributeName, &color, all);
        }
        if figure == MISSING {
            let color = NSColor::secondaryLabelColor();
            title.addAttribute_value_range(NSForegroundColorAttributeName, &color, right);
        }
    }
    title
}

fn width(text: &str, font: &NSFont) -> f64 {
    let text = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str(text),
    );
    let all = NSRange::new(0, text.length());
    // SAFETY: the attribute has the documented type.
    unsafe { text.addAttribute_value_range(NSFontAttributeName, font, all) };
    text.size().width
}

/// `name` in one line, cut short with "…" until it `fits`.
fn fitting(name: &str, fits: impl Fn(&str) -> bool) -> String {
    let mut name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if fits(&name) {
        return name;
    }
    while name.pop().is_some() {
        let short = format!("{}…", name.trim_end());
        if fits(&short) {
            return short;
        }
    }
    name
}

/// `18.2 of 32 GB`: the memory in use as the Memory panel counts it.
fn memory_text(memory: Option<MemoryStats>, decimal: char) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    memory.map_or_else(
        || MISSING.to_owned(),
        |memory| {
            let used = format!("{:.1}", memory.used as f64 / GB);
            let total = format!("{:.0} GB", memory.physical as f64 / GB);
            texts::amount_of(used.replace('.', &decimal.to_string()), total)
        },
    )
}

pub struct Ivars {
    controller: Weak<Controller>,
    pub menu: Retained<NSMenu>,
    cpu: Line,
    memory: Line,
    apps: Vec<Line>,
    icon: RefCell<Option<Retained<NSStatusItem>>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    reader: RefCell<Reader>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `MenuBar` does not
    // implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    pub struct MenuBar;

    impl MenuBar {
        #[unsafe(method(readMenu:))]
        fn read_menu(&self, _timer: Option<&AnyObject>) {
            if let Some(controller) = self.ivars().controller.load() {
                self.read(&controller);
            }
        }

        #[unsafe(method(openWindow:))]
        fn open_window(&self, _sender: Option<&AnyObject>) {
            if let Some(controller) = self.ivars().controller.load() {
                controller.bring_back();
            }
        }

        #[unsafe(method(openApp:))]
        fn open_app(&self, sender: Option<&AnyObject>) {
            let item = sender.and_then(|sender| sender.downcast_ref::<NSMenuItem>());
            if let (Some(controller), Some(item)) = (self.ivars().controller.load(), item) {
                controller.show_app(item.tag() as u64);
            }
        }
    }

    unsafe impl NSObjectProtocol for MenuBar {}

    unsafe impl NSMenuDelegate for MenuBar {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.clear();
            if let Some(controller) = self.ivars().controller.load() {
                let memory = memory_text(controller.menu_memory(), controller.decimal());
                self.ivars().memory.set(texts::MEMORY.get(), &memory);
            }
            self.schedule(FIRST);
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            self.stop();
        }
    }
);

impl MenuBar {
    /// Makes the menu and, unless a test does without it, puts its icon in the
    /// menu bar.
    pub fn new(controller: &Controller, icon: bool) -> Retained<Self> {
        let mtm = controller.mtm();
        let this = Self::alloc(mtm).set_ivars(Ivars {
            controller: Weak::new(controller),
            menu: NSMenu::new(mtm),
            cpu: Line::new(mtm),
            memory: Line::new(mtm),
            apps: (0..busiest::TOP).map(|_| Line::new(mtm)).collect(),
            icon: RefCell::new(None),
            timer: RefCell::new(None),
            reader: RefCell::default(),
        });
        // SAFETY: NSObject's `init` has this signature.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.fill(controller, mtm);
        if icon {
            this.put_icon(mtm);
        }
        this
    }

    fn fill(&self, controller: &Controller, mtm: MainThreadMarker) {
        let ivars = self.ivars();
        let menu = &ivars.menu;
        // The rows of figures are enabled by hand.
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        menu.addItem(&ivars.cpu.item);
        menu.addItem(&ivars.memory.item);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&header(mtm));
        for line in &ivars.apps {
            // SAFETY: `openApp:` takes a sender, and this object outlives its
            // menu, which nobody else keeps once the icon is gone.
            unsafe {
                line.item.setTarget(Some(self));
                line.item.setAction(Some(sel!(openApp:)));
            }
            menu.addItem(&line.item);
        }
        self.clear();
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let add = |title, target: &AnyObject, action: Sel, key: &NSString| {
            // SAFETY: every action used here takes a single `sender` argument.
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &ns(title),
                    Some(action),
                    key,
                )
            };
            // SAFETY: the targets are this object, as above, and two that live
            // as long as the app.
            unsafe { item.setTarget(Some(target)) };
            menu.addItem(&item);
        };
        let none = ns_string!("");
        add(texts::OPEN_MONIRUST, self, sel!(openWindow:), none);
        add(
            texts::REMOVE_FROM_MENU_BAR,
            controller,
            sel!(toggleMenuBarItem:),
            none,
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let app = NSApplication::sharedApplication(mtm);
        add(
            texts::QUIT_MONIRUST,
            &app,
            sel!(terminate:),
            ns_string!("q"),
        );
    }

    fn put_icon(&self, mtm: MainThreadMarker) {
        let icon = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = icon.button(mtm) {
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                ns_string!("waveform.path.ecg"),
                Some(ns_string!("monirust")),
            );
            if let Some(image) = &image {
                image.setTemplate(true);
            }
            button.setImage(image.as_deref());
            button.setToolTip(Some(ns_string!("monirust")));
            button.setAccessibilityLabel(Some(ns_string!("monirust")));
        }
        icon.setMenu(Some(&self.ivars().menu));
        *self.ivars().icon.borrow_mut() = Some(icon);
    }

    /// Takes the icon out of the menu bar.
    pub fn remove(&self) {
        self.stop();
        if let Some(icon) = self.ivars().icon.borrow_mut().take() {
            icon.setMenu(None);
            NSStatusBar::systemStatusBar().removeStatusItem(&icon);
        }
    }

    /// Called after each sample of the window: an open menu that shows its
    /// figures changes with it.
    pub fn window_sampled(&self, controller: &Controller) {
        if self.is_open() && controller.window_measures_cpu() {
            self.show(controller);
        }
    }

    pub fn is_open(&self) -> bool {
        self.ivars().timer.borrow().is_some()
    }

    fn read(&self, controller: &Controller) {
        autoreleasepool(|_| {
            let measured = self.show(controller);
            self.schedule(if measured { INTERVAL } else { BASELINE });
        });
    }

    /// Asks for the figures and writes them; returns whether there were any.
    /// Without new ones, the rows keep what they say.
    fn show(&self, controller: &Controller) -> bool {
        let started = std::time::Instant::now();
        let ivars = self.ivars();
        let decimal = controller.decimal();
        let usage = controller.menu_usage(&mut ivars.reader.borrow_mut());
        let memory = memory_text(controller.menu_memory(), decimal);
        ivars.memory.set(texts::MEMORY.get(), &memory);
        if let Some(usage) = &usage {
            self.set_usage(usage, decimal);
        }
        if std::env::var_os("MONIRUST_DEBUG").is_some() {
            eprintln!("menu read in {:?}", started.elapsed());
        }
        usage.is_some()
    }

    fn set_usage(&self, usage: &Usage, decimal: char) {
        let ivars = self.ivars();
        let total = usage
            .total
            .map_or_else(|| MISSING.to_owned(), |total| format!("{total:.0} %"));
        ivars.cpu.set(texts::CPU.get(), &total);
        for (index, line) in ivars.apps.iter().enumerate() {
            let app = usage.apps.get(index);
            line.item.setEnabled(app.is_some());
            line.item.setTag(app.map_or(0, |app| app.id as NSInteger));
            match app {
                Some(app) => line.set(&app.name, &format::percent(app.cpu, decimal)),
                None => line.set(MISSING, MISSING),
            }
        }
    }

    /// Says that nothing has been measured.
    fn clear(&self) {
        self.set_usage(&Usage::default(), '.');
    }

    fn schedule(&self, seconds: f64) {
        self.stop_timer();
        // SAFETY: `readMenu:` takes the timer as its only argument.
        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                seconds,
                self,
                sel!(readMenu:),
                None,
                false,
            )
        };
        // SAFETY: the common modes include the one of an open menu.
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        *self.ivars().timer.borrow_mut() = Some(timer);
    }

    fn stop_timer(&self) {
        if let Some(timer) = self.ivars().timer.borrow_mut().take() {
            timer.invalidate();
        }
    }

    /// Leaves nothing running and forgets the counters, which would only give
    /// an average since the menu was last open.
    fn stop(&self) {
        self.stop_timer();
        *self.ivars().reader.borrow_mut() = Reader::default();
    }
}

/// The small title above the apps. macOS has one of its own since 14.
fn header(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let title = ns(texts::MOST_CPU);
    let class: &AnyClass = NSMenuItem::class();
    if class.metaclass().responds_to(sel!(sectionHeaderWithTitle:)) {
        return NSMenuItem::sectionHeaderWithTitle(&title, mtm);
    }
    let item = NSMenuItem::new(mtm);
    let text =
        NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &title);
    let font = NSFont::menuFontOfSize(NSFont::smallSystemFontSize());
    // SAFETY: the attribute has the documented type.
    unsafe {
        text.addAttribute_value_range(NSFontAttributeName, &font, NSRange::new(0, title.length()));
    }
    item.setAttributedTitle(Some(&text));
    item.setEnabled(false);
    item
}

#[cfg(test)]
mod tests {
    use super::*;
    use monirust::lang::{Lang, with};

    #[test]
    fn memory_is_in_use_of_all_there_is() {
        const GB: u64 = 1 << 30;
        let memory = MemoryStats {
            physical: 32 * GB,
            used: 18 * GB + GB / 5,
            ..MemoryStats::default()
        };
        let text = |lang, decimal| with(lang, || memory_text(Some(memory), decimal));
        assert_eq!(text(Lang::En, '.'), "18.2 of 32 GB");
        assert_eq!(text(Lang::Es, ','), "18,2 de 32 GB");
        assert_eq!(memory_text(None, ','), MISSING);
    }

    #[test]
    fn a_long_name_is_cut_and_keeps_to_one_line() {
        let fits = |text: &str| text.chars().count() <= 8;
        assert_eq!(fitting("Atlas", fits), "Atlas");
        assert_eq!(fitting("Birch Studio Pro", fits), "Birch S…");
        assert_eq!(
            fitting("Birch  Studio", |text| text.chars().count() <= 7),
            "Birch…"
        );
        assert_eq!(fitting("a\tb\nc", fits), "a b c");
    }

    #[test]
    fn every_row_is_as_wide() {
        for (name, figure) in [
            ("Atlas", "0.3 %"),
            ("Atlas", MISSING),
            (
                "An app whose name goes on for much longer than the menu",
                "1234.5 %",
            ),
        ] {
            let width = title(name, figure, true).size().width;
            assert!((width - WIDTH).abs() < 1.0, "{name}: {width}");
        }
    }
}
