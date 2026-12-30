//! The scripts printed by `okmp4 completions`.

use std::io::Write;
use std::process::{Command, Stdio};

fn script(shell: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_okmp4"))
        .args(["completions", shell])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn completes_the_options_and_the_commands() {
    for shell in ["bash", "zsh", "fish"] {
        let script = script(shell);
        for word in ["cookies-from-browser", "doctor", "update", "completions"] {
            assert!(script.contains(word), "{shell} lacks {word}");
        }
    }
}

#[test]
fn fish_completes_the_shell_names() {
    assert!(script("fish").contains("using_subcommand completions\" -f -a \"bash zsh fish\""));
}

/// What a user of bash gets after pressing Tab.
#[test]
fn bash_completes_an_option() {
    let test = script("bash")
        + "
COMP_WORDS=(okmp4 --cook); COMP_CWORD=1
_okmp4 okmp4 --cook okmp4
echo \"${COMPREPLY[@]}\"
";
    let mut bash = Command::new("bash")
        .args(["--norc", "--noprofile"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    bash.stdin
        .take()
        .unwrap()
        .write_all(test.as_bytes())
        .unwrap();
    let output = bash.wait_with_output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "--cookies-from-browser"
    );
}
