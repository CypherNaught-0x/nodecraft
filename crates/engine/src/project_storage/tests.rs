use super::*;
use nodecraft_format::asset_source::MAX_LARGE_TOTAL_ASSET_BYTES;

fn storage(files: u64, recorded: u64) -> StorageUse {
    let limit = MAX_ASSETS as u64;
    let bytes = Meter { used: 0, limit: MAX_LARGE_TOTAL_ASSET_BYTES };
    StorageUse {
        files: Meter { used: files, limit },
        bytes,
        recovery: Some(RecoveryUse { files: Meter { used: recorded, limit }, bytes, edits: Meter { used: 0, limit: 1 << 30 } }),
    }
}

#[test]
fn a_run_that_fits_is_not_refused_and_one_that_does_not_says_how_to_make_room() {
    assert_eq!(storage(1_020, 0).refuses(4, 0), None);
    assert_eq!(storage(1_024, 1_024).refuses(0, 0), None, "a run without media needs no room");
    let full = storage(1_020, 0).refuses(16, 0).unwrap();
    assert!(full.starts_with("This run makes 16 media files and this project has room for 4 more."), "{full}");
    assert!(full.contains("Remove unused media"), "{full}");
    let busy = storage(1_000, 0).refuses(16, 20).unwrap();
    assert!(busy.contains("room for 4 more, counting the runs in progress"), "{busy}");
    assert!(storage(1_024, 0).refuses(1, 0).unwrap().contains("makes 1 media file and this project has no room for more."));
    let recorded = storage(10, 1_023).refuses(2, 0).unwrap();
    assert!(recorded.contains("room for 1 more") && recorded.ends_with("Save the project to make room."), "{recorded}");
}

#[test]
fn little_space_left_refuses_a_run_too() {
    let mut storage = storage(3, 3);
    storage.bytes.used = storage.bytes.limit - SMALLEST_RESULT * 2;
    assert_eq!(storage.refuses(2, 0), None);
    assert!(storage.refuses(3, 0).is_some());
}

#[test]
fn a_limit_is_nearly_full_from_eighty_percent_on() {
    assert!(!storage(819, 0).media_nearly_full());
    assert!(storage(820, 0).media_nearly_full() && !storage(820, 0).recovery_nearly_full());
    assert!(storage(0, 820).recovery_nearly_full() && !storage(0, 820).media_nearly_full());
    assert_eq!(storage(512, 900).percent(), 87);
    assert_eq!(Meter { used: u64::MAX, limit: 1 }.percent(), 100);
    assert_eq!(Meter { used: 0, limit: 0 }.percent(), 100);
}
