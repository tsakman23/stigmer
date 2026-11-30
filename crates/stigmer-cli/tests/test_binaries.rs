//! How the end-to-end tests get their binaries: building stigmerd for a test process must never
//! replace the CLI binary the other tests in that process are spawning.

mod common;

#[cfg(unix)]
#[test]
fn building_stigmerd_leaves_the_cli_binary_in_place() {
    use std::os::unix::fs::MetadataExt;

    let cli = common::cli_bin();
    assert_eq!(cli, common::bin("stigmer"));
    let before = std::fs::metadata(&cli)
        .expect("the CLI binary exists")
        .ino();
    // The first call in this process runs the build.
    let stigmerd = common::stigmerd_bin();
    assert!(stigmerd.is_file(), "built {}", stigmerd.display());
    let after = std::fs::metadata(&cli)
        .expect("the CLI binary still exists")
        .ino();
    assert_eq!(
        before, after,
        "building stigmerd re-linked the CLI binary while tests may be spawning it"
    );
}
