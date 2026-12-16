//! The App Library window: a searchable list of every app in the catalog plus every app installed
//! on this Mac. An `NSTableView` with a data source (rows are created for the visible part only),
//! icons are loaded lazily and cached. Nothing runs while the window is closed; the installed-app
//! scan happens on a background thread only when the window opens (and folders changed).

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver};

use crate::apps::{Action, AppId};
use crate::catalog::{self, Cat, Installed};
use crate::pacer::Waker;

fn ns(s: &str) -> Retained<NSString> { NSString::from_str(s) }
fn r(x: f64, y: f64, w: f64, h: f64) -> NSRect { NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)) }
const ROW_H: f64 = 52.0;
const BTN_TAG: isize = 1000;

/// Case- and diacritic-insensitive form used for matching.
fn fold(s: &str) -> String {
    ns(s).stringByFoldingWithOptions_locale(NSStringCompareOptions::CaseInsensitiveSearch | NSStringCompareOptions::DiacriticInsensitiveSearch, None).to_string()
}

#[derive(Clone)]
struct Row {
    key: String,
    name: String,
    fold_name: String,
    blob: String,
    bundle: Option<String>,
    url: Option<&'static str>,
    action: Option<Action>,
    accent: (f64, f64, f64),
    cat: Cat,
    path: Option<String>,
}

impl Row {
    fn from_entry(e: &'static catalog::Entry) -> Row {
        let bundle = if e.bundle.is_empty() { None } else { Some(e.bundle.to_string()) };
        Row { key: e.key(), name: e.name.to_string(), fold_name: fold(e.name),
              blob: fold(&format!("{} {} {}", e.name, e.cat.label(), e.bundle)), bundle, url: e.url(), action: e.action,
              accent: crate::apps::accent_from_hex(e.accent, e.name), cat: e.cat, path: None }
    }
    fn from_builtin(a: AppId) -> Row {
        let bundle = a.bundle().map(|b| b.to_string());
        let url = match a { AppId::ChatGpt => Some("https://chatgpt.com"), AppId::Perplexity => Some("https://www.perplexity.ai"), _ => Some("https://getsabine.com") };
        Row { key: a.key().to_string(), name: a.title().to_string(), fold_name: fold(a.title()),
              blob: fold(&format!("{} AI {}", a.title(), bundle.clone().unwrap_or_default())), bundle, url, action: None,
              accent: a.accent(), cat: Cat::Ai, path: crate::apps::installed_path(a) }
    }
    fn from_installed(i: &Installed) -> Row {
        let cat = Cat::from_ls(&i.category);
        Row { key: format!("app:{}", i.bundle), name: i.name.clone(), fold_name: fold(&i.name),
              blob: fold(&format!("{} {} {}", i.name, cat.label(), i.bundle)), bundle: Some(i.bundle.clone()), url: None, action: None,
              accent: crate::apps::accent_from_name(&i.name), cat, path: Some(i.path.clone()) }
    }
    fn status(&self) -> String {
        let kind = if self.path.is_some() { "Installed" } else if self.url.is_some() { "Web" } else { "App Store" };
        format!("{kind} · {} · {}", self.cat.label(), if crate::packs::has_pack(&self.key) { "App pack" } else { "Basic features" })
    }
}

/// An app the user asked to add (picked up by the island's tick).
pub struct AddReq { pub key: String, pub name: String, pub bundle: Option<String>, pub url: Option<&'static str>, pub action: Option<Action>, pub accent: (f64, f64, f64) }

thread_local! { static ADDS: RefCell<Vec<AddReq>> = RefCell::new(Vec::new()); }
pub fn take_adds() -> Vec<AddReq> { ADDS.with(|a| std::mem::take(&mut *a.borrow_mut())) }

struct State {
    base: Vec<Row>,
    rows: Vec<Row>,
    shown: Vec<usize>,
    added: HashSet<String>,
    icons: HashMap<String, Retained<NSImage>>,
    scanning: bool,
}

struct Ivars {
    st: RefCell<State>,
    table: Retained<NSTableView>,
    sub: Retained<NSTextField>,
    search: Retained<NSSearchField>,
    popup: Retained<NSPopUpButton>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DILibraryModel"]
    #[ivars = Ivars]
    struct LibModel;

    unsafe impl NSObjectProtocol for LibModel {}
    unsafe impl NSControlTextEditingDelegate for LibModel {}

    unsafe impl NSTableViewDataSource for LibModel {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn numberOfRowsInTableView(&self, _t: &NSTableView) -> NSInteger {
            self.ivars().st.borrow().shown.len() as NSInteger
        }
    }

    unsafe impl NSTableViewDelegate for LibModel {
        #[unsafe(method_id(tableView:viewForTableColumn:row:))]
        fn tableView_viewForTableColumn_row(&self, t: &NSTableView, _c: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<NSView>> {
            self.cell(t, row as usize)
        }
    }

    impl LibModel {
        #[unsafe(method(refilter:))]
        fn refilter_action(&self, _s: Option<&AnyObject>) { self.refilter(true); }

        #[unsafe(method(addClicked:))]
        fn add_clicked(&self, s: &NSButton) {
            let idx = unsafe { s.tag() } - BTN_TAG;
            let req = {
                let mut st = self.ivars().st.borrow_mut();
                let Some(row) = usize::try_from(idx).ok().and_then(|i| st.shown.get(i).copied()).and_then(|i| st.rows.get(i).cloned()) else { return };
                st.added.insert(row.key.clone());
                AddReq { key: row.key, name: row.name, bundle: row.bundle, url: row.url, action: row.action, accent: row.accent }
            };
            ADDS.with(|a| a.borrow_mut().push(req));
            unsafe { self.ivars().table.reloadData(); }
            crate::wake_now();
        }
    }
);

impl LibModel {
    fn cell(&self, t: &NSTableView, i: usize) -> Option<Retained<NSView>> {
        let mtm = self.mtm();
        let mut st = self.ivars().st.borrow_mut();
        let ri = *st.shown.get(i)?;
        let row = st.rows.get(ri)?.clone();
        // icon: real one for installed apps (lazily, cached); else a symbol on a tinted square
        let real = row.path.as_ref().map(|p| {
            if let Some(img) = st.icons.get(p) { return img.clone(); }
            if st.icons.len() > 600 { st.icons.clear(); }
            let img = unsafe { NSWorkspace::sharedWorkspace().iconForFile(&ns(p)) };
            st.icons.insert(p.clone(), img.clone());
            img
        });
        drop(st);
        unsafe {
            let id = ns("applibrary.row");
            let existing = t.makeViewWithIdentifier_owner(&id, None);
            let cell: Retained<NSView> = match existing {
                Some(c) => c,
                None => {
                    let w = t.bounds().size.width;
                    let c = NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), r(0.0, 0.0, w, ROW_H));
                    c.setIdentifier(Some(&id));
                    let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm), r(16.0, 10.0, 32.0, 32.0));
                    icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
                    icon.setWantsLayer(true);
                    if let Some(l) = icon.layer() { l.setCornerRadius(8.0); }
                    let name = NSTextField::labelWithString(&ns(""), mtm);
                    name.setFont(Some(&NSFont::systemFontOfSize(13.0)));
                    name.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
                    name.setFrame(r(60.0, 27.0, w - 60.0 - 110.0, 17.0));
                    name.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
                    let sub = NSTextField::labelWithString(&ns(""), mtm);
                    sub.setFont(Some(&NSFont::systemFontOfSize(11.0)));
                    sub.setTextColor(Some(&NSColor::secondaryLabelColor()));
                    sub.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
                    sub.setFrame(r(60.0, 9.0, w - 60.0 - 110.0, 15.0));
                    sub.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
                    let btn = NSButton::buttonWithTitle_target_action(&ns("Add"), Some(self), Some(sel!(addClicked:)), mtm);
                    btn.setBezelStyle(NSBezelStyle::Rounded);
                    btn.setControlSize(NSControlSize::Small);
                    btn.setFont(Some(&NSFont::systemFontOfSize(11.0)));
                    btn.setFrame(r(w - 16.0 - 84.0, 14.0, 84.0, 24.0));
                    btn.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
                    c.addSubview(&icon); c.addSubview(&name); c.addSubview(&sub); c.addSubview(&btn);
                    Retained::into_super(c)
                }
            };
            let subs = cell.subviews();
            let (Some(icon), Some(name), Some(sub), Some(btn)) = (
                subs.objectAtIndex(0).downcast::<NSImageView>().ok(), subs.objectAtIndex(1).downcast::<NSTextField>().ok(),
                subs.objectAtIndex(2).downcast::<NSTextField>().ok(), subs.objectAtIndex(3).downcast::<NSButton>().ok()) else { return Some(cell) };
            match &real {
                Some(img) => {
                    icon.setImage(Some(img));
                    icon.setContentTintColor(None);
                    if let Some(l) = icon.layer() { let c = NSColor::clearColor().CGColor(); l.setBackgroundColor(Some(&c)); }
                }
                None => {
                    let builtin = AppId::LIBRARY_BUILTINS.iter().find(|a| a.key() == row.key).copied();
                    let sym = if let Some(b) = builtin { b.symbol() }
                        else if row.bundle.is_some() && row.url.is_none() { "arrow.down.app.fill" } else if row.bundle.is_some() { "app.fill" } else { "globe" };
                    if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(sym), None) { icon.setImage(Some(&img)); }
                    icon.setContentTintColor(Some(&NSColor::whiteColor()));
                    let (cr, cg, cb) = row.accent;
                    if let Some(l) = icon.layer() { let c = NSColor::colorWithSRGBRed_green_blue_alpha(cr, cg, cb, 1.0).CGColor(); l.setBackgroundColor(Some(&c)); }
                }
            }
            name.setStringValue(&ns(&row.name));
            sub.setStringValue(&ns(&row.status()));
            let added = self.ivars().st.borrow().added.contains(&row.key);
            btn.setTitle(&ns(if added { "Added ✓" } else { "Add" }));
            btn.setEnabled(!added);
            btn.setTag(BTN_TAG + i as isize);
            Some(cell)
        }
    }

    /// Re-runs the search + category filter and reloads the table.
    fn refilter(&self, scroll_top: bool) {
        let iv = self.ivars();
        let (q, sel) = unsafe { (fold(&iv.search.stringValue().to_string()), iv.popup.indexOfSelectedItem()) };
        let tokens: Vec<&str> = q.split_whitespace().collect();
        let mut st = iv.st.borrow_mut();
        let mut scored: Vec<(u8, bool, usize)> = Vec::new();
        for (i, row) in st.rows.iter().enumerate() {
            let ok = match sel { 0 => true, 1 => row.path.is_some(), n => Cat::ALL.get((n - 2) as usize).map(|c| *c == row.cat).unwrap_or(true) };
            if !ok || !tokens.iter().all(|t| row.blob.contains(t)) { continue; }
            let score = match tokens.first() {
                None => 0,
                Some(t) if row.fold_name.starts_with(t) => 0,
                Some(t) if row.fold_name.contains(&format!(" {t}")) => 1,
                Some(t) if row.fold_name.contains(t) => 2,
                _ => 3,
            };
            scored.push((score, row.path.is_none(), i));
        }
        scored.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then_with(|| st.rows[a.2].fold_name.cmp(&st.rows[b.2].fold_name)));
        st.shown = scored.into_iter().map(|s| s.2).collect();
        let (shown, total, scanning) = (st.shown.len(), st.rows.len(), st.scanning);
        drop(st);
        let mut text = if shown == total { format!("{total} apps") } else { format!("{shown} of {total} apps") };
        if scanning { text.push_str(" · looking for installed apps…"); }
        unsafe {
            iv.sub.setStringValue(&ns(&text));
            iv.table.reloadData();
            if scroll_top && shown > 0 { iv.table.scrollRowToVisible(0); }
        }
    }

    fn set_installed(&self, installed: &[Installed]) {
        {
            let mut st = self.ivars().st.borrow_mut();
            let mut rows = st.base.clone();
            let mut by_bundle: HashMap<String, usize> = HashMap::new();
            for (i, r) in rows.iter().enumerate() { if let Some(b) = &r.bundle { by_bundle.insert(b.to_lowercase(), i); } }
            for app in installed {
                match by_bundle.get(&app.bundle.to_lowercase()) {
                    Some(&i) => rows[i].path = Some(app.path.clone()),
                    None => rows.push(Row::from_installed(app)),
                }
            }
            st.rows = rows;
            st.scanning = false;
        }
        self.refilter(false);
    }

    fn set_added(&self, keys: HashSet<String>) {
        self.ivars().st.borrow_mut().added = keys;
        unsafe { self.ivars().table.reloadData(); }
    }
}

pub struct LibraryWindow {
    window: Retained<NSWindow>,
    model: Retained<LibModel>,
    rx: Option<Receiver<Vec<Installed>>>,
    stamps: Vec<Option<std::time::SystemTime>>,
    waker: Waker,
}

impl LibraryWindow {
    pub fn new(mtm: MainThreadMarker, waker: Waker, added: HashSet<String>) -> LibraryWindow {
        const W: f64 = 640.0;
        const H: f64 = 720.0;
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm), r(0.0, 0.0, W, H),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable | NSWindowStyleMask::FullSizeContentView,
                NSBackingStoreType::Buffered, false);
            window.setTitle(&ns("App Library"));
            window.setTitlebarAppearsTransparent(true);
            window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
            window.setReleasedWhenClosed(false);
            window.setMinSize(NSSize::new(480.0, 420.0));
            window.center();

            let fx = NSVisualEffectView::new(mtm);
            fx.setMaterial(NSVisualEffectMaterial::WindowBackground);
            fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            fx.setState(NSVisualEffectState::Active);
            fx.setFrame(r(0.0, 0.0, W, H));
            window.setContentView(Some(&fx));

            let top = NSAutoresizingMaskOptions::ViewMinYMargin;
            let title = NSTextField::labelWithString(&ns("App Library"), mtm);
            title.setFont(Some(&NSFont::systemFontOfSize_weight(24.0, NSFontWeightSemibold)));
            title.setFrame(r(20.0, H - 52.0, W - 40.0, 30.0));
            title.setAutoresizingMask(top | NSAutoresizingMaskOptions::ViewWidthSizable);
            let sub = NSTextField::labelWithString(&ns(""), mtm);
            sub.setFont(Some(&NSFont::systemFontOfSize(12.0)));
            sub.setTextColor(Some(&NSColor::secondaryLabelColor()));
            sub.setFrame(r(20.0, H - 74.0, W - 40.0, 18.0));
            sub.setAutoresizingMask(top | NSAutoresizingMaskOptions::ViewWidthSizable);

            let search = NSSearchField::initWithFrame(NSSearchField::alloc(mtm), r(20.0, H - 114.0, W - 40.0 - 180.0, 28.0));
            search.setPlaceholderString(Some(&ns("Search apps, categories, bundle ids")));
            search.setSendsSearchStringImmediately(true);
            search.setAutoresizingMask(top | NSAutoresizingMaskOptions::ViewWidthSizable);
            let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), r(W - 20.0 - 170.0, H - 114.0, 170.0, 28.0), false);
            popup.addItemWithTitle(&ns("All"));
            popup.addItemWithTitle(&ns("Installed"));
            for c in Cat::ALL { popup.addItemWithTitle(&ns(c.label())); }
            popup.setAutoresizingMask(top | NSAutoresizingMaskOptions::ViewMinXMargin);

            let table = NSTableView::initWithFrame(NSTableView::alloc(mtm), r(0.0, 0.0, W, H - 130.0));
            let col = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &ns("app"));
            col.setWidth(W);
            col.setResizingMask(NSTableColumnResizingOptions::AutoresizingMask);
            table.addTableColumn(&col);
            table.setHeaderView(None);
            table.setRowHeight(ROW_H);
            table.setIntercellSpacing(NSSize::new(0.0, 0.0));
            table.setSelectionHighlightStyle(NSTableViewSelectionHighlightStyle::None);
            table.setBackgroundColor(&NSColor::clearColor());
            table.setColumnAutoresizingStyle(NSTableViewColumnAutoresizingStyle::UniformColumnAutoresizingStyle);
            table.setUsesAutomaticRowHeights(false);

            // ChatGPT, Perplexity and Sabine first (built-in send behaviour, added like any other app)
            let mut base: Vec<Row> = AppId::LIBRARY_BUILTINS.iter().map(|&a| Row::from_builtin(a)).collect();
            base.extend(catalog::CURATED.iter().filter(|e| !catalog::BUILTIN_BUNDLES.contains(&e.bundle)).map(Row::from_entry));
            let st = State { rows: base.clone(), base, shown: Vec::new(), added, icons: HashMap::new(), scanning: true };
            let model: Retained<LibModel> = {
                let this = LibModel::alloc(mtm).set_ivars(Ivars { st: RefCell::new(st), table: table.clone(), sub: sub.clone(), search: search.clone(), popup: popup.clone() });
                msg_send![super(this), init]
            };
            table.setDataSource(Some(objc2::runtime::ProtocolObject::from_ref(&*model)));
            table.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*model)));
            search.setTarget(Some(&model)); search.setAction(Some(sel!(refilter:)));
            popup.setTarget(Some(&model)); popup.setAction(Some(sel!(refilter:)));

            let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), r(0.0, 0.0, W, H - 130.0));
            scroll.setDrawsBackground(false);
            scroll.setHasVerticalScroller(true);
            scroll.setAutohidesScrollers(true);
            scroll.setBorderType(NSBorderType::NoBorder);
            scroll.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
            scroll.setDocumentView(Some(&table));

            fx.addSubview(&scroll); fx.addSubview(&title); fx.addSubview(&sub); fx.addSubview(&search); fx.addSubview(&popup);
            model.refilter(true);
            LibraryWindow { window, model, rx: None, stamps: Vec::new(), waker }
        }
    }

    pub fn show(&mut self, mtm: MainThreadMarker, added: HashSet<String>) {
        self.model.set_added(added);
        // rescan only the first time, or when an apps folder changed since the last scan
        let stamps = catalog::dir_stamps();
        if self.rx.is_none() && (self.stamps.is_empty() || stamps != self.stamps) {
            self.stamps = stamps;
            self.model.ivars().st.borrow_mut().scanning = true;
            self.model.refilter(false);
            let (tx, rx) = channel();
            let waker = self.waker.clone();
            std::thread::Builder::new().name("app-scan".into()).spawn(move || { let _ = tx.send(catalog::scan_installed()); waker.wake(); }).ok();
            self.rx = Some(rx);
        }
        unsafe {
            let app = NSApplication::sharedApplication(mtm);
            self.window.makeKeyAndOrderFront(None);
            app.activateIgnoringOtherApps(true);
            let _ = self.window.makeFirstResponder(Some(&self.model.ivars().search));
        }
    }

    /// Picks up a finished scan. Cheap when nothing is pending.
    pub fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        match rx.try_recv() {
            Ok(list) => { self.rx = None; self.model.set_installed(&list); }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => { self.rx = None; self.model.ivars().st.borrow_mut().scanning = false; self.model.refilter(false); }
            Err(_) => {}
        }
    }

    pub fn set_added(&self, keys: HashSet<String>) { self.model.set_added(keys); }
    pub fn is_visible(&self) -> bool { unsafe { self.window.isVisible() } }
}
