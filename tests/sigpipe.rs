//! A closed standard output: the binary exits quietly, as SIGPIPE would have it.
//!
//! In a file of its own on purpose. The test drops the pipe's read end and expects the binary's first write to
//! fail. A test binary runs its tests on parallel threads, and a process another test spawns in that moment holds a
//! copy of the read end from its fork until its exec, so the write could succeed and the binary rightly exit 0. With
//! no other test in this binary, nothing forks while it runs (CI saw that race once, on build 38's pin).

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod behaviour {
    use std::process::{Command, Stdio};

    #[test]
    fn a_closed_pipe_is_quiet_and_exits_141() {
        for args in [&["version"][..], &["version", "--json"][..], &["--help"][..]] {
            let (reader, writer) = std::io::pipe().expect("a pipe");
            drop(reader);
            let output = Command::new(env!("CARGO_BIN_EXE_lookingglass"))
                .args(args)
                .stdout(Stdio::from(writer))
                .stderr(Stdio::piped())
                .output()
                .expect("the binary runs");
            assert_eq!(
                output.status.code(),
                Some(141),
                "{args:?} exits as SIGPIPE would have it"
            );
            assert!(output.stderr.is_empty(), "{args:?} says nothing about it");
        }
    }
}
