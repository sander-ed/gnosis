use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, ensure};
use tempfile::TempDir;

const FILE_LIMIT: usize = 16 * 1024 * 1024;
const PACK_LIMIT: usize = 256 * 1024 * 1024;

#[derive(Debug)]
pub struct AccessDenied;

impl std::fmt::Display for AccessDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("repository access denied or unavailable")
    }
}

pub fn validate_repository(repository: &str) -> Result<()> {
    ensure!(
        !repository.chars().any(char::is_control),
        "invalid repository path"
    );
    if Path::new(repository).is_absolute() {
        return Ok(());
    }

    let (authority, path) = if let Some(url) = repository.strip_prefix("https://") {
        let (host, path) = url
            .split_once('/')
            .context("missing HTTPS repository path")?;
        ensure!(
            !host.contains('@'),
            "embedded HTTPS credentials are not allowed"
        );
        (host, path)
    } else if let Some(url) = repository.strip_prefix("ssh://") {
        url.split_once('/').context("missing SSH repository path")?
    } else {
        let (host, path) = repository
            .split_once(':')
            .context("expected HTTPS, SSH, scp-style or absolute local repository path")?;
        ensure!(
            !path.starts_with([':', '-']) && !path.starts_with("//"),
            "unsupported repository transport"
        );
        (host, path)
    };

    let host = if let Some((user, host)) = authority.split_once('@') {
        ensure!(
            !user.is_empty() && !user.starts_with('-') && !user.contains(':'),
            "invalid SSH user"
        );
        host
    } else {
        authority
    };
    ensure!(
        !host.is_empty()
            && !host.starts_with(['-', ':'])
            && !host.contains('@')
            && authority.chars().all(|c| c.is_ascii_alphanumeric()
                || matches!(c, '.' | '-' | '_' | ':' | '@' | '[' | ']'))
            && !path.trim().is_empty()
            && !path.contains(['?', '#', '\\']),
        "invalid repository address"
    );
    Ok(())
}

pub fn validate_branch(branch: &str) -> Result<()> {
    ensure!(
        !branch.starts_with('-')
            && !matches!(branch, "HEAD" | "@")
            && !branch.ends_with('.')
            && !branch.contains("..")
            && !branch.contains("@{")
            && !branch.contains([' ', '~', '^', ':', '?', '*', '[', '\\'])
            && !branch.bytes().any(|b| b.is_ascii_control())
            && branch.split('/').all(|part| {
                !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock")
            }),
        "invalid Git branch: {branch:?}"
    );
    Ok(())
}

#[derive(Default)]
pub struct Store {
    snapshots: Vec<Snapshot>,
}

impl Store {
    pub fn fetch(&mut self, repository: &str, branch: Option<&str>) -> Result<&Snapshot> {
        if let Some(i) = self.snapshots.iter().position(|s| {
            s.repository == repository && branch.map_or(s.default_branch, |b| b == s.branch)
        }) {
            return Ok(&self.snapshots[i]);
        }
        let snapshot = Snapshot::fetch(repository, branch)?;
        self.snapshots.push(snapshot);
        Ok(self.snapshots.last().unwrap())
    }
}

#[derive(Debug)]
pub struct Snapshot {
    pub branch: String,
    pub revision: String,
    repository: String,
    default_branch: bool,
    directory: TempDir,
    entries: BTreeMap<String, Entry>,
}

#[derive(Debug)]
struct Entry {
    mode: String,
    oid: String,
}

impl Snapshot {
    fn fetch(repository: &str, branch: Option<&str>) -> Result<Self> {
        validate_repository(repository)?;
        let directory = tempfile::tempdir().context("creating temporary bare Git repository")?;
        let mut clone = git();
        clone.current_dir(directory.path()).args([
            "-c",
            "fetch.fsckObjects=true",
            "clone",
            "--quiet",
            "--bare",
            "--template=",
            "--no-local",
            "--no-tags",
            "--single-branch",
            "--depth=1",
            "--no-recurse-submodules",
        ]);
        if let Some(branch) = branch {
            validate_branch(branch)?;
            clone.args(["--branch", branch]);
        }
        clone.env(
            "GIT_ALLOW_PROTOCOL",
            if Path::new(repository).is_absolute() {
                "file"
            } else {
                "https:ssh"
            },
        );
        // Git mistakes the drive colon in a canonical \\?\C:\... path for an SSH separator.
        let source = repository
            .strip_prefix(r"\\?\")
            .filter(|path| cfg!(windows) && Path::new(path).is_absolute())
            .unwrap_or(repository);
        clone.env("LC_ALL", "C");
        if let Err(error) = output(clone.args(["--", source, "."]), 8192) {
            // Private Git hosts may conceal repository existence with a 404.
            let message = error.to_string().to_ascii_lowercase();
            if [
                "permission denied",
                "authentication failed",
                "could not read username",
                "repository not found",
                "returned error: 403",
                "returned error: 401",
                "returned error: 404",
                "access denied",
            ]
            .iter()
            .any(|signal| message.contains(signal))
                || (Path::new(repository).is_absolute() && message.contains("does not exist"))
            {
                return Err(error.context(AccessDenied));
            }
            return Err(error.context("fetching Git repository"));
        }

        let local = |args: &[&str], limit| {
            output(
                git()
                    .current_dir(directory.path())
                    .arg("--git-dir=.")
                    .args(args),
                limit,
            )
        };
        let head =
            local(&["symbolic-ref", "HEAD"], 4096).context("expected a Git branch, not a tag")?;
        let actual = head
            .trim_end_matches(['\r', '\n'])
            .strip_prefix("refs/heads/")
            .context("expected a Git branch")?;
        ensure!(
            branch.is_none_or(|b| b == actual),
            "unexpected branch {actual}"
        );
        let revision = local(&["rev-parse", "--verify", "HEAD^{commit}"], 128)
            .context("repository has no branch tip")?;

        let tree = local(
            &["ls-tree", "-rtz", "HEAD", "--", "gnosis.toml", "gnosis"],
            FILE_LIMIT,
        )?;
        let mut entries = BTreeMap::new();
        for record in tree.split_terminator('\0') {
            let (info, path) = record.split_once('\t').context("invalid Git tree entry")?;
            let (mode, oid) = info.rsplit_once(' ').context("invalid Git tree object")?;
            let entry = Entry {
                mode: mode.into(),
                oid: oid.into(),
            };
            ensure!(
                entries.insert(path.into(), entry).is_none(),
                "duplicate Git path: {path:?}"
            );
        }
        Ok(Self {
            branch: actual.into(),
            revision: revision.trim_end().into(),
            repository: repository.into(),
            default_branch: branch.is_none(),
            directory,
            entries,
        })
    }

    pub fn manifest(&self) -> Result<Option<Vec<u8>>> {
        self.entries
            .get("gnosis.toml")
            .map(|entry| self.file("gnosis.toml", entry))
            .transpose()
    }

    pub fn indexes(&self) -> Result<BTreeMap<String, Vec<u8>>> {
        let indexes = self.entries.iter().filter_map(|(path, entry)| {
            let name = path.strip_prefix("gnosis/")?.strip_suffix("/index.md")?;
            (!name.contains('/') && !name.starts_with('.')).then_some((name, entry))
        });
        self.blobs(indexes)
    }

    pub fn index(&self, name: &str) -> Result<Vec<u8>> {
        validate_component(name)?;
        let path = format!("gnosis/{name}/index.md");
        let entry = self
            .entries
            .get(&path)
            .with_context(|| format!("missing {path}"))?;
        self.file(&path, entry)
    }

    /// Whether the branch tip still publishes this pack.
    pub fn has_pack(&self, name: &str) -> bool {
        self.entries
            .contains_key(&format!("gnosis/{name}/index.md"))
    }

    pub fn pack(&self, name: &str) -> Result<BTreeMap<String, Vec<u8>>> {
        validate_component(name)?;
        let prefix = format!("gnosis/{name}/");
        ensure!(
            self.entries.contains_key(&format!("{prefix}index.md")),
            "missing {prefix}index.md"
        );
        let files = self
            .entries
            .range(prefix.clone()..)
            .map_while(|(path, entry)| path.strip_prefix(&prefix).map(|path| (path, entry)))
            .filter(|(_, entry)| entry.mode != "040000 tree");
        let pack = self.blobs(files)?;
        ensure!(
            pack.contains_key("index.md"),
            "expected regular file {prefix}index.md"
        );
        Ok(pack)
    }

    fn file(&self, path: &str, entry: &Entry) -> Result<Vec<u8>> {
        Ok(self.blobs([(path, entry)])?.remove(path).unwrap())
    }

    fn blobs<'a>(
        &self,
        files: impl IntoIterator<Item = (&'a str, &'a Entry)>,
    ) -> Result<BTreeMap<String, Vec<u8>>> {
        let mut command = git();
        command
            .current_dir(self.directory.path())
            .args([
                "--git-dir=.",
                "cat-file",
                "--batch=%(objecttype) %(objectsize)",
            ])
            .stdin(Stdio::piped());
        run(&mut command, |child| {
            let mut input = child.stdin.take().unwrap();
            let mut output = BufReader::new(child.stdout.take().unwrap());
            let mut pack = BTreeMap::new();
            let mut remaining = PACK_LIMIT;
            for (path, entry) in files {
                for component in path.split('/') {
                    validate_component(component)?;
                }
                ensure!(
                    entry.mode == "100644 blob",
                    "expected non-executable regular file: {path:?} (Git mode {})",
                    entry.mode
                );
                writeln!(input, "{}", entry.oid)?;
                let mut header = String::new();
                (&mut output).take(128).read_line(&mut header)?;
                let size: usize = header
                    .strip_prefix("blob ")
                    .and_then(|s| s.strip_suffix('\n'))
                    .context("invalid Git blob response")?
                    .parse()?;
                ensure!(size <= FILE_LIMIT, "{path:?} exceeds 16 MiB");
                ensure!(size <= remaining, "pack exceeds 256 MiB");
                remaining -= size;
                let mut bytes = vec![0; size];
                output.read_exact(&mut bytes)?;
                let mut end = [0];
                output.read_exact(&mut end)?;
                ensure!(end[0] == b'\n', "invalid Git blob terminator");
                pack.insert(path.to_owned(), bytes);
            }
            Ok(pack)
        })
    }
}

fn validate_component(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && !name.ends_with(['.', ' '])
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control)
            && !name.eq_ignore_ascii_case(".git")
            && !name.eq_ignore_ascii_case("git~1"),
        "unsafe Git path component: {name:?}"
    );
    Ok(())
}

fn git() -> Command {
    let mut command = Command::new("git");
    command
        .args([
            "--no-pager",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "credential.interactive=false",
        ])
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes")
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    for key in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(key);
    }
    command
}

fn output(command: &mut Command, limit: usize) -> Result<String> {
    run(command, |child| {
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= limit, "Git output exceeds {limit} bytes");
        String::from_utf8(bytes).context("Git returned non-UTF-8 names")
    })
}

fn run<T>(command: &mut Command, read: impl FnOnce(&mut Child) -> Result<T>) -> Result<T> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting Git")?;
    let stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.take(8192).read_to_end(&mut bytes);
        bytes
    });
    let result = read(&mut child);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let errors = errors.join().unwrap();
    let value = result?;
    ensure!(
        status.success(),
        "Git failed ({status}): {}",
        String::from_utf8_lossy(&errors).trim()
    );
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_git_transports_but_not_helpers_or_http_credentials() {
        for url in [
            "https://example.org/team/repo",
            "ssh://git@example.org:2222/team/repo.git",
            "git@example.org:team/repo.git",
        ] {
            assert!(validate_repository(url).is_ok(), "{url}");
        }
        for url in [
            "ext::command",
            "https::other",
            "file:///somewhere",
            "https://user:pass@example.org/repo",
            "http://user@example.org/repo",
            "-option:repo",
            "git@-option:repo",
            "../relative",
        ] {
            assert!(validate_repository(url).is_err(), "{url}");
        }
    }

    #[test]
    fn validates_branch_components_and_ref_syntax_offline() {
        assert!(validate_branch("feature/v1.2").is_ok());
        for branch in [
            "", "-x", "HEAD", "a//b", "a/.b", "a.lock/b", "a..b", "a.", "a@{1}", "x:y", "a\nb",
        ] {
            assert!(validate_branch(branch).is_err(), "{branch:?}");
        }
    }

    #[test]
    fn rejects_paths_that_can_escape_or_write_git_metadata() {
        for name in ["", ".", "..", "a/b", "a\\b", ".GiT", ".git.", "GIT~1", "C:"] {
            assert!(validate_component(name).is_err(), "{name}");
        }
    }
}
