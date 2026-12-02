fn main() {
  println!("cargo:rerun-if-changed=build.rs");
  // The VFS is POSIX-only. Non-unix targets build an empty crate and never compile vfs.c.
  if std::env::var_os("CARGO_CFG_UNIX").is_none() {
    return;
  }
  let mut build = cc::Build::new();
  build.file("src/vfs.c");
  if std::env::var_os("CARGO_FEATURE_TEST_HOOKS").is_some() {
    build.define("KUNTU_TEST_HOOKS", None);
  }
  build.compile("kuntu_vfs");
  println!("cargo:rerun-if-changed=src/vfs.c");
}
