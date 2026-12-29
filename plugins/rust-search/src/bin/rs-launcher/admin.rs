//! Run as administrator for a search result (#4578).
use crate::*;
use std::collections::VecDeque;
use std::sync::Mutex;
use winrust_common::apps;

pub(crate) const WM_ADMIN: u32 = WM_APP + 15;

/// Whether Apps folder entries can be elevated. Asking the shell takes tens of milliseconds, so a worker asks and
/// the answers are kept.
#[derive(Default)]
struct Probes {
    known: HashMap<String, bool>,
    queue: VecDeque<String>,
    busy: bool,
}

impl Probes {
    /// Replaces what is still to be asked with the unknown entries of `ids`, in their order.
    fn want(&mut self, ids: impl IntoIterator<Item = String>) {
        self.queue = ids.into_iter().filter(|id| !self.known.contains_key(id)).collect();
    }
    fn first(&mut self, id: &str) {
        if self.known.contains_key(id) { return; }
        self.queue.retain(|q| q != id);
        self.queue.push_front(id.to_string());
    }
}

static PROBES: Mutex<Option<Probes>> = Mutex::new(None);

fn probes<R>(f: impl FnOnce(&mut Probes) -> R) -> R {
    f(PROBES.lock().unwrap().get_or_insert_with(Probes::default))
}

/// The kept answer for the Apps folder entry `id`; None while it is not known.
pub(crate) fn known_admin(id: &str) -> Option<bool> {
    probes(|p| p.known.get(id).copied())
}

/// Asks about the Apps folder entries among the rows on screen, top first.
pub(crate) fn probe_results(h: HWND) {
    let ids: Vec<String> = st(|s| if s.run { vec![] } else { s.results.iter().filter_map(|r| apps::id_of(r)).map(str::to_string).collect() });
    if ids.is_empty() { return; }
    probes(|p| p.want(ids));
    start_probes(h);
}

/// Asks about `id` before the others.
pub(crate) fn probe_first(h: HWND, id: &str) {
    probes(|p| p.first(id));
    start_probes(h);
}

fn start_probes(h: HWND) {
    let start = probes(|p| !p.queue.is_empty() && !std::mem::replace(&mut p.busy, true));
    if !start { return; }
    let hw = h as isize;
    let spawned = std::thread::Builder::new().spawn(move || unsafe {
        let _com = ComStaGuard::enter();
        while let Some(id) = probes(|p| {
            let next = p.queue.pop_front();
            p.busy = next.is_some();
            next
        }) {
            let can = apps::can_run_as_admin(&id);
            probes(|p| p.known.insert(id, can));
            PostMessageW(hw as HWND, WM_ADMIN, 0, 0);
        }
    });
    if spawned.is_err() { probes(|p| p.busy = false); }
}

/// The menu of an Apps folder entry: open, run as administrator when it can, add to Start, pin in search.
pub(crate) fn app_menu(admin: bool) -> Vec<usize> {
    if admin { vec![0, 1, 4, 5] } else { vec![0, 4, 5] }
}

/// Adds the elevation item to an open menu that was shown before the answer came. The highlighted item stays the same.
fn offer_admin(m: &mut MenuSt) -> bool {
    if m.items != app_menu(false) { return false; }
    m.items = app_menu(true);
    m.len = m.items.len();
    if m.hot > 0 { m.hot += 1; }
    true
}

/// A probe answered: an open menu of an entry that can be elevated gets its item.
pub(crate) unsafe fn admin_probed(h: HWND) {
    let grown = st(|s| {
        if s.run { return false; }
        let Some(m) = s.menu.as_mut() else { return false };
        let grown = apps::id_of(&m.path).and_then(known_admin) == Some(true) && offer_admin(m);
        if grown { s.th = target_height(s); }
        grown
    });
    if grown { start_anim(h); }
}

/// Starts the search result `p` as administrator. The UAC prompt of an Apps folder entry is waited for on a worker.
pub(crate) unsafe fn open_admin(h: HWND, p: &str) {
    AllowSetForegroundWindow(u32::MAX);
    hide(h);
    if let Some(id) = apps::id_of(p) {
        let name = apps::usage_name(p, apps::name_of);
        let id = id.to_string();
        std::thread::spawn(move || {
            if apps::run_as_admin(&id) && let Some(name) = name { winrust_common::usage::bump(&name); }
        });
        return;
    }
    if quick::split(p).is_none() {
        recent::remember(p);
    }
    ShellExecuteW(null_mut(), wide("runas").as_ptr(), wide(p).as_ptr(), null(), null(), SW_SHOWNORMAL);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_menu_offers_elevation_only_when_supported() {
        assert_eq!(app_menu(true), [0, 1, 4, 5]);
        assert_eq!(app_menu(false), [0, 4, 5]);
    }

    #[test]
    fn a_late_answer_keeps_the_highlighted_menu_item() {
        let items = app_menu(false);
        let mut m = MenuSt { len: items.len(), items, x: 0, y: 0, hot: 1, path: String::new(), f: 1.0 };
        assert!(offer_admin(&mut m));
        assert_eq!((m.len, m.items[m.hot]), (4, 4));
        assert!(!offer_admin(&mut m), "once");
    }

    #[test]
    fn probes_skip_known_entries_and_put_the_asked_one_first() {
        let mut p = Probes::default();
        p.known.insert("a".into(), true);
        p.want(["a", "b", "c"].map(String::from));
        assert_eq!(p.queue, ["b", "c"]);
        p.first("c");
        p.first("a");
        assert_eq!(p.queue, ["c", "b"]);
    }
}
