use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::{MainThreadMarker, NSString};

use crate::events::{PlatformEvent, push};
use crate::tray::TrayError;

const TAG_SHOW: isize = 1;
const TAG_HIDE: isize = 2;
const TAG_RESTORE: isize = 3;
const TAG_QUIT: isize = 4;

#[derive(Default)]
struct TrayMenuIvars;

define_class!(
    #[unsafe(super = objc2_foundation::NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TrayMenuIvars]
    struct TrayMenuTarget;

    unsafe impl NSObjectProtocol for TrayMenuTarget {}

    impl TrayMenuTarget {
        #[unsafe(method(menuItemSelected:))]
        fn menu_item_selected(&self, sender: &NSMenuItem) {
            match sender.tag() {
                TAG_SHOW => push(PlatformEvent::ShowMainWindow),
                TAG_HIDE => push(PlatformEvent::HideMainWindow),
                TAG_RESTORE => push(PlatformEvent::RestoreInteraction),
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
    // Menus do not retain their target; keep the delegate alive here.
    target: Retained<TrayMenuTarget>,
    menu: Retained<NSMenu>,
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

pub fn install() -> Result<TrayRegistration, TrayError> {
    let mtm = MainThreadMarker::new().ok_or(TrayError::NotMainThread)?;

    let status_bar = NSStatusBar::systemStatusBar();
    let item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        button.setTitle(&NSString::from_str("盘"));
    }

    let target = TrayMenuTarget::new(mtm);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);

    menu.addItem(&menu_item(mtm, &target, "显示盘伴", TAG_SHOW));
    menu.addItem(&menu_item(mtm, &target, "隐藏盘伴", TAG_HIDE));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, &target, "恢复鼠标交互", TAG_RESTORE));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, &target, "退出盘伴", TAG_QUIT));

    item.setMenu(Some(&menu));

    Ok(TrayRegistration { item, target, menu })
}

impl Drop for TrayRegistration {
    fn drop(&mut self) {
        let _ = (&self.menu, &self.target);
        let status_bar = NSStatusBar::systemStatusBar();
        status_bar.removeStatusItem(&self.item);
    }
}
