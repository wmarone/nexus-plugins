//! What a button does when it fires.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use nexus_plugin_common::{Error, Result};
use serde::Deserialize;

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Verb {
    /// Start a program and leave it running.
    Run,
}

/// A configured verb.
pub enum Action {
    Run(Run),
}

impl Action {
    pub fn new(verb: Verb, target: Option<&str>, base_dir: &Path) -> Result<Action> {
        match verb {
            Verb::Run => Ok(Action::Run(Run::new(target.unwrap_or_default(), base_dir)?)),
        }
    }

    pub fn fire(&mut self) -> Result<()> {
        match self {
            Action::Run(run) => run.start(),
        }
    }

    /// Collect anything that has finished, without waiting.
    pub fn reap(&mut self) {
        match self {
            Action::Run(run) => run.reap(),
        }
    }
}

/// The program is not tracked: its output is discarded, its exit status is
/// ignored, and it is not stopped when the instance shuts down.
pub struct Run {
    program: PathBuf,
    args: Vec<String>,
    /// Programs not yet seen to exit. Waited on only to avoid zombies on
    /// Unix, and without a thread, which `shutdown` would have to stop.
    children: Vec<Child>,
}

impl Run {
    fn new(target: &str, base_dir: &Path) -> Result<Run> {
        let mut words = split_command(target).into_iter();
        let program = words
            .next()
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| Error::new("config: 'target' is required for verb 'run'"))?;
        Ok(Run {
            program: resolve(&program, base_dir),
            args: words.collect(),
            children: Vec::new(),
        })
    }

    fn start(&mut self) -> Result<()> {
        let child = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Error(format!("cannot start '{}': {e}", self.program.display())))?;
        self.children.push(child);
        Ok(())
    }

    fn reap(&mut self) {
        self.children
            .retain_mut(|c| matches!(c.try_wait(), Ok(None)));
    }
}

/// A bare name is looked up on `PATH`. A relative path with a folder in it is
/// relative to the config file's folder.
fn resolve(program: &str, base_dir: &Path) -> PathBuf {
    let path = Path::new(program);
    if path.is_relative() && path.components().count() > 1 {
        base_dir.join(path)
    } else {
        path.to_path_buf()
    }
}

/// Split a command line into program and arguments. Whitespace separates
/// words, double quotes group (and are removed), and there are no escapes, so
/// Windows paths keep their backslashes: `"C:\Program Files\a.exe" -x`.
fn split_command(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quoted = false;
    for ch in line.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_words_and_quotes() {
        assert_eq!(split_command("notepad.exe a.txt"), ["notepad.exe", "a.txt"]);
        assert_eq!(split_command("  a   b  "), ["a", "b"]);
        assert_eq!(
            split_command(r#""C:\Program Files\x\a.exe" -f "my file.txt" z"#),
            [r"C:\Program Files\x\a.exe", "-f", "my file.txt", "z"]
        );
        assert_eq!(split_command(r#"a "" b"#), ["a", "", "b"]);
        assert!(split_command("   ").is_empty());
    }

    #[test]
    fn only_relative_paths_with_folders_use_the_config_folder() {
        let base = Path::new("/cfg");
        assert_eq!(resolve("notepad.exe", base), Path::new("notepad.exe"));
        assert_eq!(resolve("tools/a", base), Path::new("/cfg/tools/a"));
        assert_eq!(resolve("./a", base), Path::new("/cfg/./a"));
        assert_eq!(resolve("/usr/bin/a", base), Path::new("/usr/bin/a"));
    }

    #[cfg(unix)]
    #[test]
    fn runs_without_waiting_and_reaps_later() {
        let marker = std::env::temp_dir().join(format!("winbuttons-run-{}", std::process::id()));
        let target = format!("touch \"{}\"", marker.display());
        let mut run = Run::new(&target, Path::new(".")).unwrap();
        run.start().unwrap();
        assert_eq!(run.children.len(), 1);
        for _ in 0..200 {
            run.reap();
            if run.children.is_empty() {
                std::fs::remove_file(&marker).unwrap();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("program did not finish");
    }
}
