//! F10's read-only recommendation report is populated exclusively by the row's Confirm action.

use std::sync::OnceLock;

use larp_gpu::hwinfo::{self, Desktop};

use crate::recommendation::Report;

static REPORT: OnceLock<Report> = OnceLock::new();

pub(super) fn request() {
    request_once(&REPORT, hwinfo::detect);
}

fn request_once(cache: &OnceLock<Report>, probe: impl FnOnce() -> Desktop) -> &Report {
    cache.get_or_init(|| Report::new(probe()))
}

pub(super) fn current() -> Option<&'static Report> {
    REPORT.get()
}

#[cfg(test)]
pub(super) fn mock_menu_report() -> (super::State, Report) {
    use larp_gpu::hwinfo::{Adapter, AdapterSource, Selection};

    let state = super::State {
        path: std::path::PathBuf::new(),
        file: super::file::File::parse(""),
        opts: Vec::new(),
        menu: Default::default(),
        manager: None,
        live: false,
        applied: false,
    };
    let desktop = Desktop {
        adapter: Selection::Found(Adapter {
            name: "AMD Radeon RX 9060 XT".to_owned(),
            vendor_id: 0x1002,
            device_id: 1,
            dedicated_bytes: 16 << 30,
            source: AdapterSource::DxgiHighPerformance,
        }),
        primary_size: Some([2560, 1440]),
    };
    (state, Report::new(desktop))
}

#[cfg(test)]
#[test]
fn afc_f10_caches_even_an_unsuccessful_probe_until_the_process_exits() {
    use larp_gpu::hwinfo::Selection;

    let cache = OnceLock::new();
    assert!(cache.get().is_none());
    let first = request_once(&cache, || Desktop { adapter: Selection::Unavailable, primary_size: None });
    let second = request_once(&cache, || panic!("a confirmed lookup is cached even when DXGI has no adapter"));
    assert!(std::ptr::eq(first, second));
    assert_eq!(second.menu_lines().len(), 1);
}
