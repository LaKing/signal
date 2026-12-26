use crate::stacks::relative_folder as relative_path;
use std::path::Path;

#[test]
fn a_folder_is_written_relative_to_the_project() {
    let from = Path::new("/a/b/project");
    assert_eq!(
        relative_path(from, Path::new("/a/b/project/sub")).as_deref(),
        Some("./sub")
    );
    assert_eq!(
        relative_path(from, Path::new("/a/b/other")).as_deref(),
        Some("../other")
    );
    assert_eq!(
        relative_path(from, Path::new("/a/x/y")).as_deref(),
        Some("../../x/y")
    );
}
