use std::fs;
use std::path::Path;
use std::sync::mpsc;

use signal_project::archive;

use super::saving::{SETTLE_TRIES, Saving, settle};
use super::{Document, look};

/// Packings that fail, or do not check, are tried again within the
/// bound; the first that checks is settled.
#[test]
fn a_failed_or_changed_packing_is_tried_again() {
    let mut tries = 0;
    let packed = settle(
        || {
            tries += 1;
            if tries <= 2 {
                Err("gone")
            } else {
                Ok(vec![tries])
            }
        },
        |bytes| bytes == [4],
    );
    assert_eq!(packed, Ok((vec![4], true)));
    assert_eq!(tries, 4);
}

/// A folder that never settles: at most `SETTLE_TRIES + 1` packings, the
/// last one made written unsettled; one that never packs fails.
#[test]
fn a_packing_that_never_settles_is_unsettled() {
    let mut tries = 0u8;
    let packed = settle(
        || -> Result<Vec<u8>, &str> {
            tries += 1;
            Ok(vec![tries])
        },
        |_| false,
    );
    let last = u8::try_from(SETTLE_TRIES + 1).unwrap();
    assert_eq!(packed, Ok((vec![last], false)));
    assert_eq!(tries, last);

    // The last packing failed: the last one made.
    let mut tries = 0;
    let packed = settle(
        || {
            tries += 1;
            if tries > SETTLE_TRIES {
                Err("gone")
            } else {
                Ok(vec![1])
            }
        },
        |_| false,
    );
    assert_eq!(packed, Ok((vec![1], false)));

    let failed = settle(|| Err::<Vec<u8>, _>("gone"), |_| true);
    assert_eq!(failed, Err("gone"));
}

/// A save whose packing did not settle keeps the folder edited, though
/// its files look as when it started, and asks for a comparison with
/// what it wrote.
#[test]
fn an_unsettled_save_keeps_the_folder_edited() {
    let base = std::env::temp_dir().join(format!("signal-ui-unsettled-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let pulse = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/pulse");
    let file = base.join("pulse.signal");
    archive::write_atomic(&file, &archive::pack(&pulse).unwrap()).unwrap();
    for settled in [false, true] {
        let mut document = Document::open(&file, &base.join("Open")).unwrap();
        let bytes = archive::pack(document.working()).unwrap();
        let (_, result) = mpsc::sync_channel(1);
        document.saving = Some(Saving {
            ticket: 7,
            file: file.clone(),
            rename: false,
            id: "0123456789abcdef0123456789abcdef".to_owned(),
            look: look(document.working()),
            result,
        });
        document.finish_save(Ok(Ok((bytes, settled))));
        assert_eq!(document.take_saved(), vec![(7, Ok(file.clone()))]);
        assert_eq!(document.edited(), !settled, "settled {settled}");
        assert_eq!(document.wanted, !settled);
        document.close(true);
    }
    fs::remove_dir_all(&base).unwrap();
}
