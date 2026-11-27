use kuntu_scan::{scan_directory_cooperative, IgnoredMode, ScanControl, ScanOptions, ScanOutcome};

#[test]
fn cancelled_scan_admits_no_nodes() {
  let control = ScanControl::default();
  control.cancel();
  let options = ScanOptions {
    directories: vec![std::env::temp_dir()],
    ignore_hidden: false,
    full_path: false,
    respect_gitignore: false,
    ignored_mode: IgnoredMode::Exclude,
    follow_symlinks: false,
  };

  match scan_directory_cooperative(options, control.clone(), None) {
    ScanOutcome::Cancelled { progress } => {
      assert_eq!(progress, control.progress());
      assert_eq!(progress.admitted, 0);
    }
    outcome => panic!("expected cancellation, got {outcome:?}"),
  }
}
