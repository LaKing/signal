use super::unrestored;

/// ADR 0037, editable insides: a failed put-back is said, never "nothing changed".
#[test]
fn a_side_file_not_put_back_is_said() {
    assert_eq!(
        unrestored(&[("composites/a.toml".to_owned(), Ok(true))]),
        ""
    );
    let said = unrestored(&[
        ("composites/a.toml".to_owned(), Ok(false)),
        (
            "composites/b.toml".to_owned(),
            Err(std::io::Error::other("disk full")),
        ),
    ]);
    assert_eq!(
        said,
        "; composites/a.toml could not be put back (another writer changed it meanwhile; its edit is kept); composites/b.toml could not be put back (disk full): it holds the patch"
    );
}
