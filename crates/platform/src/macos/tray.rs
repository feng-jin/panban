use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSControlStateValue, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{MainThreadMarker, NSBundle, NSData, NSString};

use crate::events::{PlatformEvent, push};
use crate::tray::{TrayError, menu_state};

const TAG_SHOW_HIDE: isize = 1;
const TAG_ALWAYS_ON_TOP: isize = 2;
const TAG_PASSTHROUGH: isize = 3;
const TAG_LOCKED: isize = 4;
const TAG_SETTINGS: isize = 5;
const TAG_UPDATE: isize = 6;
const TAG_QUIT: isize = 7;
const TAG_SEARCH: isize = 8;
const TAG_RESTORE: isize = 9;
const TAG_SUMMARY: isize = 10;

const STATE_OFF: NSControlStateValue = 0;
const STATE_ON: NSControlStateValue = 1;

#[derive(Default)]
struct TrayMenuIvars;

define_class!(
    #[unsafe(super = objc2_foundation::NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TrayMenuIvars]
    struct TrayMenuTarget;

    unsafe impl NSObjectProtocol for TrayMenuTarget {}

    // The menu is built once; this hook refreshes titles and checkmarks from
    // the UI's snapshot right before AppKit displays it, so the menu can never
    // show a stale toggle.
    unsafe impl NSMenuDelegate for TrayMenuTarget {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            sync_menu(menu);
        }
    }

    impl TrayMenuTarget {
        #[unsafe(method(menuItemSelected:))]
        fn menu_item_selected(&self, sender: &NSMenuItem) {
            match sender.tag() {
                TAG_RESTORE => push(PlatformEvent::RestoreInteraction),
                TAG_SHOW_HIDE => push(PlatformEvent::ToggleMainWindow),
                TAG_ALWAYS_ON_TOP => push(PlatformEvent::ToggleAlwaysOnTop),
                TAG_PASSTHROUGH => push(PlatformEvent::TogglePassthrough),
                TAG_LOCKED => push(PlatformEvent::ToggleLocked),
                TAG_SEARCH => push(PlatformEvent::OpenSearch),
                TAG_SETTINGS => push(PlatformEvent::OpenSettings),
                TAG_UPDATE => push(PlatformEvent::CheckForUpdates),
                TAG_QUIT => push(PlatformEvent::Quit),
                _ => {}
            }
        }
    }
);

impl TrayMenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TrayMenuIvars);
        unsafe { msg_send![super(this), init] }
    }
}

pub struct TrayRegistration {
    item: Retained<NSStatusItem>,
    // Menus do not retain their target or delegate; keep both alive here.
    _target: Retained<TrayMenuTarget>,
    _menu: Retained<NSMenu>,
}

fn menu_item(
    mtm: MainThreadMarker,
    target: &TrayMenuTarget,
    title: &str,
    tag: isize,
) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    item.setTag(tag);
    unsafe {
        item.setTarget(Some(target));
        item.setAction(Some(sel!(menuItemSelected:)));
    }
    item
}

fn set_check(menu: &NSMenu, tag: isize, checked: bool) {
    if let Some(item) = menu.itemWithTag(tag) {
        item.setState(if checked { STATE_ON } else { STATE_OFF });
    }
}

/// Refreshes the menu from the state the UI last published.
fn sync_menu(menu: &NSMenu) {
    let state = menu_state();

    if let Some(item) = menu.itemWithTag(TAG_SUMMARY) {
        item.setTitle(&NSString::from_str(&state.summary));
        item.setEnabled(false);
    }
    if let Some(item) = menu.itemWithTag(TAG_SEARCH) {
        item.setEnabled(state.can_search);
    }
    if let Some(item) = menu.itemWithTag(TAG_RESTORE) {
        item.setHidden(!state.passthrough);
    }
    if let Some(item) = menu.itemWithTag(TAG_SHOW_HIDE) {
        item.setTitle(&NSString::from_str(if state.visible {
            "全部收起"
        } else {
            "显示悬浮窗"
        }));
    }
    set_check(menu, TAG_ALWAYS_ON_TOP, state.always_on_top);
    set_check(menu, TAG_PASSTHROUGH, state.passthrough);
    set_check(menu, TAG_LOCKED, state.locked);
}

/// Menu bar artwork from `Contents/Resources/menubar.pdf`.
///
/// The image is a template (pure black plus alpha) so AppKit recolours it for
/// light and dark menu bars. Running straight from `cargo run` there is no
/// bundle to read, and the caller falls back to the text title.
fn menu_bar_image() -> Option<Retained<NSImage>> {
    // Prefer the copy inside the bundle so it can be replaced without a
    // rebuild; fall back to the artwork compiled in, which is what `cargo run`
    // (a bare executable with no bundle) needs.
    if let Some(resources) = NSBundle::mainBundle().resourcePath() {
        let path = NSString::from_str(&format!("{resources}/menubar.pdf"));
        if let Some(image) = NSImage::initWithContentsOfFile(NSImage::alloc(), &path) {
            image.setTemplate(true);
            return Some(image);
        }
    }
    let bytes = include_bytes!("../../../../assets/menubar.pdf");
    let data = unsafe {
        NSData::dataWithBytes_length(bytes.as_ptr() as *const std::ffi::c_void, bytes.len())
    };
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    image.setTemplate(true);
    Some(image)
}

pub fn install() -> Result<TrayRegistration, TrayError> {
    let mtm = MainThreadMarker::new().ok_or(TrayError::NotMainThread)?;

    let status_bar = NSStatusBar::systemStatusBar();
    let item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        button.setAccessibilityLabel(Some(&NSString::from_str("盘伴")));
        match menu_bar_image() {
            Some(image) => button.setImage(Some(&image)),
            None => button.setTitle(&NSString::from_str("盘")),
        }
        // The shortcut has no menu equivalent outside the menu, so the tooltip
        // is where it stays discoverable.
        let hint = menu_state().hotkey;
        if !hint.is_empty() {
            button.setToolTip(Some(&NSString::from_str(&format!(
                "盘伴 · {hint} 显示/隐藏"
            ))));
        }
    }

    let target = TrayMenuTarget::new(mtm);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);

    menu.addItem(&menu_item(mtm, &target, "盘伴", TAG_SUMMARY));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, &target, "全部收起", TAG_SHOW_HIDE));
    menu.addItem(&menu_item(mtm, &target, "恢复交互", TAG_RESTORE));
    menu.addItem(&menu_item(mtm, &target, "添加自选…", TAG_SEARCH));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, &target, "始终置顶", TAG_ALWAYS_ON_TOP));
    menu.addItem(&menu_item(mtm, &target, "鼠标穿透", TAG_PASSTHROUGH));
    menu.addItem(&menu_item(mtm, &target, "锁定位置", TAG_LOCKED));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, &target, "设置…", TAG_SETTINGS));
    menu.addItem(&menu_item(mtm, &target, "检查更新…", TAG_UPDATE));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, &target, "退出盘伴", TAG_QUIT));

    menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    sync_menu(&menu);

    item.setMenu(Some(&menu));

    Ok(TrayRegistration {
        item,
        _target: target,
        _menu: menu,
    })
}

impl Drop for TrayRegistration {
    fn drop(&mut self) {
        let status_bar = NSStatusBar::systemStatusBar();
        status_bar.removeStatusItem(&self.item);
    }
}
